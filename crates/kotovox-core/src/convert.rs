//! The entry point: typed keys and context in, ranked candidates out.

use crate::latin::{self, LatinWords};
use crate::lattice::{Lattice, Prefix, Sources};
use crate::lexicon::Lexicon;
use crate::lm::{LanguageModel, Token};
use crate::memory::Memory;
use crate::scheme::Scheme;
use crate::{MAX_INPUT, search};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
/// Limits for the search and the displayed candidate list.
pub struct Options {
    /// Hypotheses kept per position. More is slower and slightly more accurate.
    pub width: usize,
    /// Whole-input candidates to offer first.
    pub sentences: usize,
    /// Candidates visible at once.
    pub page: usize,
    /// Upper limit for the whole list.
    pub limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self { width: 8, sentences: 2, page: 5, limit: 300 }
    }
}

#[derive(Clone, Debug, PartialEq)]
/// A selectable conversion of all or part of the input.
pub struct Candidate {
    /// Text to insert when selected, before optional spacing.
    pub text: String,
    /// How many bytes of the input it replaces.
    pub consumed: usize,
    /// Where each character or Latin word ends in the input.
    pub splits: Vec<u8>,
}

#[derive(Clone, Debug, Default)]
/// Ranked candidates and preedit layout for one input.
pub struct Conversion {
    /// Distinct text choices in display order.
    pub candidates: Vec<Candidate>,
    /// Syllable boundaries of the best reading, for showing the input with gaps.
    pub boundaries: Vec<usize>,
}

/// Reusable decoder shared by sessions on the same input method thread.
pub struct Converter {
    /// Dictionary used to build the search graph.
    pub lexicon: Lexicon,
    /// Built-in and personal Latin names.
    pub latin: LatinWords,
    /// User selections used to rank future conversions.
    pub memory: Memory,
    scheme: Scheme,
    model: Box<dyn LanguageModel>,
    cache: search::Cache,
    transient: bool,
    tokens: Vec<Option<Token>>,
}

impl Converter {
    /// Review runs between compositions. A correction can start its own model search.
    pub(crate) fn corrected(&mut self, before: &str, change: &crate::revision::Change) {
        let context = self.model.correction_features(before);
        self.cache = search::Cache::default();
        self.memory.correct(&change.heard, &change.meant, change.is_sure(), context.as_ref());
    }

    /// Bind a dictionary to its matching spelling scheme and precompute model token IDs.
    pub fn new(lexicon: Lexicon, scheme: Scheme, memory: Memory, model: Box<dyn LanguageModel>) -> Self {
        let mut buffer = [0; 4];
        let tokens = lexicon.chars().iter().map(|c| model.token(c.encode_utf8(&mut buffer))).collect();
        let mut latin = LatinWords::parse(lexicon.latin());
        latin.refresh_learned(memory.latin_words());
        Self {
            lexicon,
            latin,
            memory,
            scheme,
            model,
            tokens,
            cache: search::Cache::default(),
            transient: false,
        }
    }

    /// Forgets the text in the model, for example after a password field.
    pub fn clear_context(&mut self) {
        self.cache = search::Cache::default();
        self.model.clear();
    }

    pub(crate) fn refresh_learned(&mut self) {
        self.latin.refresh_learned(self.memory.latin_words());
    }

    /// Converts `raw`. Returns `None` as soon as `cancelled` says so.
    pub fn convert(
        &mut self,
        raw: &str,
        context: &str,
        options: Options,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Conversion> {
        self.convert_for(raw, context, options, cancelled, false)
    }

    pub(crate) fn convert_for(
        &mut self,
        raw: &str,
        context: &str,
        options: Options,
        cancelled: &dyn Fn() -> bool,
        transient: bool,
    ) -> Option<Conversion> {
        // Even identical keystrokes can have different lattice edges and
        // rankings when the previous field could use personal spellings.
        if self.transient != transient {
            self.clear_context();
            self.transient = transient;
        }
        if cancelled() {
            return None;
        }
        let mut result = Conversion::default();
        if raw.is_empty()
            || raw.len() > MAX_INPUT
            || !raw.bytes().all(|b| b.is_ascii_alphabetic() || b == b'\'')
        {
            return Some(result);
        }
        // Borrow local spellings for this conversion only. Most recent casing wins.
        let nearby: Vec<_> = latin::words_in(context).rev().take(32).collect();
        let public = transient.then(|| (self.latin.builtins(), Memory::default()));
        let (latin, memory) = match &public {
            Some((latin, memory)) => (latin, memory),
            None => (&self.latin, &self.memory),
        };
        let sources = Sources {
            lexicon: &self.lexicon,
            scheme: &self.scheme,
            latin,
            memory,
            tokens: &self.tokens,
            nearby: &nearby,
        };
        let mut lattice = Lattice::build(raw, &sources, &*self.model, self.cache.previous.take());
        if lattice.edges.first().is_some_and(Vec::is_empty) {
            // Only a Latin word fits, such as `mac`. Still offer what its beginning could mean.
            let plain = Lattice::build_plain(raw, &sources, &*self.model);
            (lattice.words, lattice.singles) = (plain.words, plain.singles);
        }
        let covered = lattice.edges.len();
        let lone = lattice.best_splits.len() <= 1;
        let sentences = if lone && lattice.words.is_empty() { options.page } else { options.sentences };
        // Keep the usual prefix list for short words and unfinished input.
        let more = if covered == raw.len() && lattice.best_splits.len() >= 3 && options.limit > options.page {
            sentences.min(options.page.saturating_sub(2))
        } else {
            0
        };
        let settings = search::Settings {
            width: options.width.clamp(1, 16),
            results: sentences.max(1),
            more,
            cancelled,
        };
        let found = search::run(&mut lattice, &mut *self.model, context, &settings, &mut self.cache)?;
        result.boundaries = found.first().map_or_else(|| lattice.best_splits.clone(), |s| s.splits.clone());
        if covered < raw.len() {
            result.boundaries.push(raw.len());
        }

        let mut list = List { seen: HashSet::new(), items: Vec::new(), limit: options.limit };
        // An earlier choice for exactly these keys comes first.
        let keys = raw.to_ascii_lowercase();
        for learned in memory.get(&keys) {
            list.add(learned.text.clone(), learned.splits.clone());
        }
        let mut found = found.into_iter();
        for s in found.by_ref().take(settings.results) {
            list.add(s.text, s.splits.into_iter().map(|end| end as u8).collect());
        }
        for word in lattice.latin.first().into_iter().flatten() {
            if word.end == raw.len() {
                list.add(word.text.clone(), vec![word.end as u8]);
            }
        }
        let rank = |list: &mut Vec<Prefix>| {
            list.sort_by(|a, b| {
                let whole = |p: &Prefix| p.splits.last().is_some_and(|&e| usize::from(e) == covered);
                whole(b).cmp(&whole(a)).then(b.score.total_cmp(&a.score))
            });
        };
        rank(&mut lattice.words);
        rank(&mut lattice.singles);
        // Keep room for single characters on the first page, then alternate.
        let mut words = std::mem::take(&mut lattice.words).into_iter();
        let mut singles = std::mem::take(&mut lattice.singles).into_iter();
        while list.items.len() + 2 < options.page {
            let Some(w) = words.next() else { break };
            list.add(w.text, w.splits);
        }
        while list.items.len() < options.page {
            let Some(s) = singles.next() else { break };
            list.add(s.text, s.splits);
        }
        let reserved = list.items.len().max(options.page);
        while list.items.len() < options.limit {
            let next = (words.next(), singles.next());
            if next.0.is_none() && next.1.is_none() {
                break;
            }
            for p in [next.0, next.1].into_iter().flatten() {
                list.add(p.text, p.splits);
            }
        }
        result.candidates = list.finish(found, reserved, options.page, covered);
        self.cache.previous = lattice.saved_prefix();
        Some(result)
    }
}

struct List {
    seen: HashSet<String>,
    items: Vec<Candidate>,
    limit: usize,
}

impl List {
    /// Keep every first-page shortcut. A further sentence can move a
    /// prefix to page three only if a shorter choice for the same start
    /// and the same key boundaries remains visible. Otherwise the new
    /// sentence itself waits until page three.
    fn finish(
        mut self,
        more: impl Iterator<Item = search::Sentence>,
        mut at: usize,
        page: usize,
        covered: usize,
    ) -> Vec<Candidate> {
        let end = page.saturating_mul(2);
        for s in more {
            if at > self.items.len() || at >= self.limit {
                break;
            }
            if !self.seen.insert(s.text.clone()) {
                continue;
            }
            if at < end && self.items.len() >= end {
                let visible = &self.items[..end];
                let redundant = (at..end).rev().find(|&i| {
                    let word = &visible[i];
                    word.consumed < covered
                        && word.splits.len() > 1
                        && visible.iter().any(|p| {
                            p.consumed < word.consumed
                                && word.splits.starts_with(&p.splits)
                                && word.text.starts_with(&p.text)
                        })
                });
                if let Some(i) = redundant {
                    self.items[i..end].rotate_left(1);
                } else {
                    at = end;
                }
            }
            if at < self.limit {
                let splits = s.splits.into_iter().map(|end| end as u8).collect();
                self.items.insert(at, Candidate { text: s.text, consumed: covered, splits });
                at += 1;
            }
        }
        self.items.truncate(self.limit);
        self.items
    }

    fn add(&mut self, text: String, splits: Vec<u8>) {
        if self.items.len() < self.limit && self.seen.insert(text.clone()) {
            let consumed = splits.last().map_or(0, |&e| e.into());
            self.items.push(Candidate { text, consumed, splits });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extra_sentence_only_delays_a_prefix_with_the_same_boundaries() {
        let choices = |split, limit| {
            let mut list = List { items: Vec::new(), seen: HashSet::new(), limit };
            for (text, ends) in [
                ("山水蓝", vec![4, 8, 11]),
                ("山水", vec![4, 8]),
                ("山", vec![4]),
                ("闪", vec![4]),
                ("山税", vec![split, 8]),
                ("善", vec![4]),
            ] {
                list.add(text.to_owned(), ends);
            }
            let variants = ["山水蓝", "山水兰", "山水篮"]
                .map(|s| search::Sentence { text: s.to_owned(), splits: vec![4, 8, 11] });
            list.finish(variants.into_iter(), 3, 3, 11).into_iter().map(|c| c.text).collect::<Vec<_>>()
        };
        assert_eq!(choices(4, 8), ["山水蓝", "山水", "山", "山水兰", "闪", "善", "山水篮", "山税"]);
        assert_eq!(choices(3, 8), ["山水蓝", "山水", "山", "闪", "山税", "善", "山水兰", "山水篮"]);
        assert_eq!(choices(3, 6), ["山水蓝", "山水", "山", "闪", "山税", "善"]);
    }
}
