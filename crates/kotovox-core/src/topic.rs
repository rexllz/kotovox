//! Short-lived vocabulary for one field. Only the selected terms travel to
//! the decoder. Repetition alone never trains permanent memory.
use crate::dictation::is_name;
use crate::latin::{self, LatinWords};
use crate::lexicon::Lexicon;
use crate::measure;
use crate::revision::{Change, WholeWord};
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

pub(crate) const TURNS: usize = 8;
pub(crate) const LIMIT: usize = 12;
// Bound both collection and matching when someone dictates a very long message.
pub(crate) const CHARS: usize = 512;
// Bound the reverse dictionary lookup even for repeated long passages.
const HAN_CANDIDATES: usize = 64;
// In eighths of a nearby name. A new pair of mentions has normal
// strength. A direct edit starts stronger and ages over the same window.
const VOTE: [u8; TURNS] = [5, 3, 2, 2, 1, 1, 1, 1];
const EDIT: [u8; TURNS] = [12, 10, 8, 6, 4, 3, 2, 1];
pub(crate) const MAX_STRENGTH: u8 = EDIT[0];

pub(crate) fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

fn initials(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|c| c.is_ascii_uppercase())
}

pub(crate) fn valid(s: &str) -> bool {
    if s.is_ascii() {
        is_name(s)
            || initials(s)
            || measure::valid(s)
            || s.len() <= 32
                && s.split_once(' ').is_some_and(|(a, b)| latin::acceptable(a) && latin::acceptable(b))
    } else {
        (2..=4).contains(&s.chars().count()) && s.chars().all(han)
    }
}

struct Turn {
    at: Instant,
    terms: HashMap<String, String>,
    edits: Vec<String>,
    whole: Option<WholeWord>,
}
impl Turn {
    fn new(at: Instant, text: &str) -> Self {
        let mut terms = HashMap::new();
        let text = measure::tail(text, CHARS);
        // Whole runs only. Do not extract fragments from paths or identifiers.
        let split = |c: char| !c.is_ascii() || ",;!?()[]{}<>\"".contains(c);
        for part in text.split(split) {
            let term = part.trim().trim_end_matches(['.', ':']);
            if valid(term) && !measure::valid(term) {
                terms.insert(term.to_ascii_lowercase(), term.into());
            }
            // In an English sentence, also recognize a whole acronym or a
            // name with internal capitals. A slash, dot or underscore is
            // never a word boundary here. Each turn still has one vote.
            for word in term.split_ascii_whitespace().filter(|w| w.len() != term.len()) {
                if initials(word) || is_name(word) && word.bytes().skip(1).any(|c| c.is_ascii_uppercase()) {
                    terms.insert(word.to_ascii_lowercase(), word.into());
                }
            }
        }
        // Keep the case of metric prefixes. For example mV and MV are
        // different quantities, even if a Latin name would fold the case.
        for word in measure::in_text(text) {
            terms.insert(word.into(), word.into());
        }
        // A repeated character sequence still has to be a dictionary word.
        for part in text.split(|c| !han(c)) {
            for (i, _) in part.char_indices() {
                for n in 2..=4 {
                    // All characters in these Han ranges occupy three UTF-8 bytes.
                    if let Some(word) = part.get(i..i + 3 * n) {
                        terms.entry(word.into()).or_default();
                    }
                }
            }
        }
        Self { at, terms, edits: Vec::new(), whole: None }
    }
}

/// Bounded vocabulary of one field. Drop it when the field changes.
#[derive(Default)]
pub struct Topic(VecDeque<Turn>);
impl Topic {
    /// Add one committed turn. A repeated term gets at most one vote per turn.
    pub fn observe(&mut self, at: Instant, text: &str) {
        if self.0.len() == TURNS {
            self.0.pop_front();
        }
        self.0.push_back(Turn::new(at, text));
    }

    /// Count a typed line once. Re-reading a field for a preview is never a new vote.
    pub(crate) fn typed(&mut self, line: &str) {
        if line.trim().is_empty() {
            return;
        }
        self.observe(Instant::now(), line);
        let Some(turn) = self.0.back_mut() else { return };
        for s in measure::in_text(line).rev().take(LIMIT) {
            if !turn.edits.iter().any(|t| t == s) {
                turn.edits.push(s.into());
            }
        }
    }

    // A literal re-entry or an undo must win immediately. Never let an older
    // correction resurface when a newer one is withdrawn.
    pub(crate) fn accept_literal(&mut self, line: &str) {
        for turn in &mut self.0 {
            if turn.whole.as_ref().is_some_and(|word| word.matches(line)) {
                turn.whole = None;
            }
        }
    }

    pub(crate) fn prefer(&mut self, at: Instant, word: WholeWord) {
        self.retire(&word.heard);
        for turn in &mut self.0 {
            turn.whole = None;
        }
        if let Some(turn) = self.0.iter_mut().rev().find(|t| t.at == at) {
            turn.whole = Some(word);
        }
    }

    pub(crate) fn whole(&self) -> Option<&WholeWord> {
        self.0.iter().rev().find_map(|turn| turn.whole.as_ref())
    }

    // A corrected spelling can have votes from several earlier turns.
    fn retire(&mut self, heard: &str) {
        let key = heard.to_ascii_lowercase();
        for turn in &mut self.0 {
            turn.terms.remove(&key);
            turn.edits.retain(|s| !s.eq_ignore_ascii_case(heard));
        }
    }

    pub(crate) fn revise(&mut self, at: Instant, changes: &[Change], old: &str, written: &str) {
        // Check both sides of the cursor for a replacement. Numbers never
        // enter the persistent spelling memory through this path.
        if old != written
            && let Some(turn) = self.0.iter_mut().rev().find(|t| t.at == at)
        {
            for s in measure::in_text(written).rev().take(LIMIT) {
                if turn.edits.len() < LIMIT
                    && !turn.edits.iter().any(|w| w == s)
                    && measure::corrected(old, written, s)
                {
                    turn.edits.push(s.into());
                }
            }
        }
        for change in changes {
            self.retire(&change.heard);
            if valid(&change.meant)
                && let Some(turn) = self.0.iter_mut().rev().find(|r| r.at == at)
                && turn.edits.len() < LIMIT
            {
                turn.edits.push(change.meant.clone());
            }
        }
    }

    /// Drop expired turns and return terms and their strengths in eighths.
    pub fn hints(&mut self, ttl: Duration, lexicon: &Lexicon, latin: &LatinWords) -> (Vec<String>, Vec<u8>) {
        self.0.retain(|t| t.at.elapsed() < ttl);
        let mut result = Vec::<String>::new();
        let mut strengths = Vec::new();
        let mut counts = HashMap::new();
        for (age, turn) in self.0.iter().rev().enumerate() {
            for edit in turn.edits.iter().rev() {
                if !result.iter().any(|s| same(s, edit)) {
                    result.push(edit.clone());
                    strengths.push(EDIT[age]);
                }
            }
            for (key, value) in &turn.terms {
                let term = if value.is_empty() { key } else { value };
                let (_, _, count, score) = counts.entry(key).or_insert((term, age, 0usize, 0u8));
                *count += 1;
                *score += VOTE[age];
            }
        }
        // A single utterance, however repetitive, cannot vote twice. Stop
        // suggesting stale topics after four turns without another mention.
        let mut repeated: Vec<_> =
            counts.into_values().filter(|(_, age, n, _)| *n >= 2 && *age < TURNS / 2).collect();
        repeated.sort_unstable_by_key(|(s, age, _, score)| {
            (std::cmp::Reverse(*score), *age, !s.is_ascii(), std::cmp::Reverse(s.len()), *s)
        });
        let mut han_left = HAN_CANDIDATES;
        let mut added = 0;
        for (term, _, _, score) in repeated {
            if term.is_ascii() {
                if !term.contains(' ') && !measure::valid(term) && !latin.likely_name(term) {
                    continue;
                }
            } else {
                if han_left == 0 {
                    continue;
                }
                han_left -= 1;
                if !lexicon.topic_word(term) {
                    continue;
                }
            }
            let key = term.to_ascii_lowercase();
            if let Some(i) = result.iter().position(|s| same(s, term)) {
                strengths[i] = strengths[i].max(score.min(MAX_STRENGTH));
            } else if measure::valid(term) || !result.iter().any(|s| s.to_ascii_lowercase().contains(&key)) {
                result.push(term.clone());
                strengths.push(score.min(MAX_STRENGTH));
                added += 1;
            }
            if added == LIMIT {
                break;
            }
        }
        // Stable order keeps explicit edits first when strengths tie.
        let mut ranked: Vec<_> = result.into_iter().zip(strengths).collect();
        ranked.sort_by_key(|(_, strength)| std::cmp::Reverse(*strength));
        ranked.into_iter().take(LIMIT).unzip()
    }
}

fn same(a: &str, b: &str) -> bool {
    a == b || a.eq_ignore_ascii_case(b) && !measure::valid(a)
}
