// SPDX-License-Identifier: GPL-3.0-only
//
// Portions of this lattice representation are ported and modified (2026) from
// Fcitx5 Nuiro by tsubaki39 (https://github.com/tsubaki39/fcitx5-nuiro, GPL-3.0-only),
// extended in Kotovox with competing Latin word edges and incremental replay.

//! Everything the typed keys could mean: characters, the words they form, and Latin words.

use crate::latin::{Kind, LatinWords, MAX_WORD};
use crate::lexicon::{CharId, Lexicon};
use crate::lm::{LanguageModel, Token};
use crate::memory::Memory;
use crate::scheme::{Arc, Scheme};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// One possible character for one syllable.
#[derive(Clone)]
pub struct Glyph {
    pub char: char,
    pub token: Option<Token>,
    /// `ln(1 + frequency)` as a word of its own, or -infinity if it only occurs inside words.
    pub log_count: f32,
    pub penalty: f32,
    term: Option<u32>,
    /// Best share of a word prior among terms starting at this glyph.
    pub best_start: f32,
}

#[derive(Clone)]
pub struct Edge {
    pub end: usize,
    pub cost: f32,
    pub glyphs: Vec<Glyph>,
    /// Tokens of the glyphs, for looking up all probabilities at once.
    pub tokens: Vec<Token>,
    index: HashMap<CharId, u32, BuildHasherDefault<CharHasher>>,
}

/// A dictionary word across several syllables.
pub struct Term {
    previous: Option<u32>,
    first_label: u32,
    pub length: u32,
    pub prior: f32,
}

/// The character a term needs at one step: which edge end, and which glyph on that edge.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Label {
    pub end: u32,
    pub glyph: u32,
}

#[derive(PartialEq)]
pub struct LatinEdge {
    pub end: usize,
    pub text: String,
    pub tokens: Vec<Option<Token>>,
    pub prior: f32,
    pub cost: f32,
}

/// A word or character at the start of the input, for the lower part of the candidate list.
#[derive(Clone)]
pub struct Prefix {
    pub text: String,
    pub first: Option<Token>,
    pub splits: Vec<u8>,
    pub score: f32,
}

pub struct Lattice {
    checkpoint: Option<Checkpoint>,
    /// Last search position with identical input and no edge skipping past it.
    pub replay: usize,
    pub edges: Vec<Vec<Edge>>,
    pub latin: Vec<Vec<LatinEdge>>,
    pub words: Vec<Prefix>,
    pub singles: Vec<Prefix>,
    terms: Vec<Term>,
    labels: Vec<Label>,
    /// Boundaries of the cheapest reading, used when nothing can be converted.
    pub best_splits: Vec<usize>,
    /// Logs of the dictionary totals for words and for single characters.
    pub total: f32,
    pub character_total: f32,
}

/// Character ids are small and dense, so mixing them is enough.
#[derive(Default, Clone)]
struct CharHasher(u64);
impl Hasher for CharHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|&b| self.write_u16(b.into()));
    }
    fn write_u16(&mut self, v: u16) {
        self.0 = (self.0 ^ u64::from(v)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    }
}

pub struct Sources<'a> {
    pub lexicon: &'a Lexicon,
    pub scheme: &'a Scheme,
    pub latin: &'a LatinWords,
    pub memory: &'a Memory,
    /// Model token of each dictionary character.
    pub tokens: &'a [Option<Token>],
    /// Latin words near the cursor, most recent first.
    pub nearby: &'a [&'a str],
}

/// How far above the cheapest reading another reading may cost. `ln 8`.
const TOLERANCE: f32 = 2.08;
/// Bounds the dictionary walk for inputs of initials only.
const MAX_BRANCHES: usize = 2048;
/// `ln(1 + 100)`: rarer words are not offered for a lone unfinished syllable.
const COMMON: f32 = 4.615;

fn latin_prior(kind: Kind, nearby: bool) -> f32 {
    match kind {
        _ if nearby => -5.0,
        Kind::Personal => -6.5,
        Kind::Technical => -8.5,
        Kind::Ordinary => -13.0,
    }
}
/// A word outside all lists: a base price, and one per letter.
const UNLISTED: (f32, f32) = (-8.0, -1.6);
/// Letters before an unfinished technical word is completed.
const COMPLETE_FROM: usize = 4;
/// Doubt about a listed word that starts inside a syllable: `za|imac` for `zai|mac`.
const SPLIT_SYLLABLE: f32 = 2.0;
const MAX_UNLISTED: usize = 4;

// A dictionary walk can add characters several steps ahead. Keep those
// unfinished edges as they looked at the cut, before later walks touched them.
// The final graph itself already holds the complete rows before the cut.
struct Checkpoint {
    generation: u64,
    stats: crate::lexicon::Stats,
    start: usize,
    terms: usize,
    labels: usize,
    inspected: Vec<Vec<(usize, f32, crate::scheme::Form)>>,
    frontier: Vec<Vec<Edge>>,
    words: Vec<Prefix>,
    singles: Vec<Prefix>,
}

// A learned word can change between keys. Rebuild a matching prefix instead
// of keeping a second copy of personal spellings to compare.
fn has_learned(keys: &str, until: usize, memory: &Memory) -> bool {
    !memory.is_empty()
        && (0..until).any(|at| {
            (at + 1..=(at + memory.longest()).min(keys.len()))
                .any(|end| memory.get(&keys[at..end]).iter().any(|entry| !entry.text.is_ascii()))
        })
}

impl Checkpoint {
    fn matches(&self, arcs: &[Vec<Arc<'_>>], keys: &str, sources: &Sources<'_>) -> bool {
        self.inspected.len() < arcs.len()
            && self.generation == sources.lexicon.generation
            && self.stats == sources.lexicon.stats
            && self.inspected.iter().zip(arcs).all(|(old, list)| {
                old.len() == list.len()
                    && old
                        .iter()
                        .zip(list)
                        .all(|((end, cost, form), a)| *end == a.end && *cost == a.cost && form == a.form)
            })
            && !has_learned(keys, self.start, sources.memory)
    }
}

impl Lattice {
    pub fn build(raw: &str, sources: &Sources<'_>, model: &dyn LanguageModel, old: Option<Self>) -> Self {
        Self::build_from(raw, sources, model, true, old)
    }

    /// Reads the input, or as much of its beginning as possible, without any Latin word.
    pub fn build_plain(raw: &str, sources: &Sources<'_>, model: &dyn LanguageModel) -> Self {
        Self::build_from(raw, sources, model, false, None)
    }

    fn build_from(
        raw: &str,
        sources: &Sources<'_>,
        model: &dyn LanguageModel,
        with_latin: bool,
        old: Option<Self>,
    ) -> Self {
        let lower = raw.to_ascii_lowercase();
        let end = raw.len();
        // Capital letters are never Pinyin.
        let upper = |a: &Arc<'_>| raw[a.start..a.end].bytes().any(|b| b.is_ascii_uppercase());
        let (mut arcs, alternatives) = sources.scheme.arcs(&lower);
        arcs.iter_mut().for_each(|list| list.retain(|a| !upper(a)));
        let inside = inside_syllable(&arcs);
        let mut latin: Vec<Vec<LatinEdge>> = (0..=end).map(|_| Vec::new()).collect();
        if with_latin {
            latin = find_latin(raw, &lower, &inside, sources, model);
            add_unlisted(raw, &arcs, &inside, &mut latin, sources, model);
        }

        // Price every edge by how much it costs beyond the cheapest way to read the whole input.
        let mut rest = vec![f32::INFINITY; end + 1];
        rest[end] = 0.0;
        for i in (0..end).rev() {
            let syllables = arcs[i].iter().map(|a| a.cost + rest[a.end]);
            let words = latin[i].iter().map(|w| w.cost + rest[w.end]);
            rest[i] = syllables.chain(words).fold(f32::INFINITY, f32::min);
        }
        let mut lattice = Self {
            checkpoint: None,
            replay: 0,
            edges: Vec::new(),
            latin: Vec::new(),
            words: Vec::new(),
            singles: Vec::new(),
            terms: Vec::new(),
            labels: Vec::new(),
            best_splits: Vec::new(),
            total: sources.lexicon.stats.total,
            character_total: sources.lexicon.stats.characters,
        };
        if rest[0].is_infinite() {
            // The end cannot be reached: still offer words for the beginning.
            let far = reachable(&arcs, &latin).iter().rposition(|&seen| seen).unwrap_or(0);
            if far > 0 {
                return Self::build_from(&raw[..far], sources, model, with_latin, old);
            }
            return lattice;
        }
        let mut done = vec![f32::INFINITY; end + 1];
        done[0] = 0.0;
        for i in 0..end {
            let here = done[i];
            arcs[i].retain_mut(|a| {
                a.cost += rest[a.end] - rest[i];
                here + a.cost <= TOLERANCE
            });
            latin[i].retain_mut(|w| {
                w.cost += rest[w.end] - rest[i];
                here + w.cost <= TOLERANCE
            });
            for (e, cost) in
                arcs[i].iter().map(|a| (a.end, a.cost)).chain(latin[i].iter().map(|w| (w.end, w.cost)))
            {
                done[e] = done[e].min(here + cost);
            }
        }
        alternatives.add(&mut arcs, |first, vowel| {
            let lexicon = sources.lexicon;
            lexicon.follow(0, &first.readings).any(|(node, cost)| {
                cost == 0.0
                    && lexicon
                        .follow(node, &vowel.readings)
                        .any(|(pair, extra)| extra == 0.0 && lexicon.words(pair, 2).next().is_some())
            })
        });
        let mut at = 0;
        while at < end {
            let next =
                arcs[at].iter().map(|a| (a.cost, a.end)).chain(latin[at].iter().map(|w| (w.cost, w.end)));
            let Some((_, e)) = next.min_by(|a, b| a.0.total_cmp(&b.0)) else { break };
            lattice.best_splits.push(e);
            at = e;
        }
        lattice.latin = latin;
        let (start_at, mut inspected) = lattice.restore(old, &arcs, &lower, sources);
        let resume = lattice.edges.len();
        lattice.edges.extend(arcs[resume..].iter().map(|list| {
            let edge = |a: &Arc<'_>| {
                // An initial expands into many characters. Reserve space once
                // for common readings, with a bound for custom dictionaries.
                let capacity = if a.form.partial { (a.form.readings.len() * 16).min(512) } else { 0 };
                Edge {
                    end: a.end,
                    cost: a.cost,
                    glyphs: Vec::with_capacity(capacity),
                    tokens: Vec::new(),
                    index: HashMap::with_capacity_and_hasher(capacity, Default::default()),
                }
            };
            list.iter().map(edge).collect::<Vec<_>>()
        }));
        // The plain fallback uses only the lists at the beginning.
        let starts = if with_latin { end } else { 1 };
        // Leave at least six letters for completions and spelling repairs.
        // Move the cut in blocks to avoid copying the frontier at every key.
        const STRIDE: usize = 4;
        let cut = starts.saturating_sub(6) / STRIDE * STRIDE;
        for start in start_at..starts {
            if start == cut
                && start > start_at
                && inspected < end
                && !has_learned(&lower, start, sources.memory)
            {
                inspected = inspected.max(start);
                lattice.capture(start, inspected, &arcs, sources.lexicon);
            }
            if done[start].is_finite() && !arcs[start].is_empty() {
                let mut walk = Walk {
                    lattice: &mut lattice,
                    sources,
                    arcs: &arcs,
                    end,
                    path: Vec::new(),
                    branches: [0; 33],
                    inspected: &mut inspected,
                };
                walk.visit(0, start, 0.0);
                lattice.add_learned(&lower, start, &arcs, sources);
            }
        }
        let unknown = sources.tokens.iter().flatten().next().copied().unwrap_or(0);
        for edge in lattice.edges[start_at..].iter_mut().flatten() {
            edge.tokens = edge.glyphs.iter().map(|g| g.token.unwrap_or(unknown)).collect();
        }
        lattice
    }

    fn capture(&mut self, start: usize, inspected: usize, arcs: &[Vec<Arc<'_>>], lexicon: &Lexicon) {
        self.checkpoint = Some(Checkpoint {
            start,
            stats: lexicon.stats,
            generation: lexicon.generation,
            terms: self.terms.len(),
            labels: self.labels.len(),
            inspected: arcs[..inspected]
                .iter()
                .map(|list| list.iter().map(|a| (a.end, a.cost, a.form.clone())).collect())
                .collect(),
            frontier: self.edges[start..inspected].to_vec(),
            words: self.words.clone(),
            singles: self.singles.clone(),
        });
    }

    fn restore(
        &mut self,
        old: Option<Self>,
        arcs: &[Vec<Arc<'_>>],
        keys: &str,
        sources: &Sources<'_>,
    ) -> (usize, usize) {
        let Some(mut prev) = old else { return (0, 0) };
        let Some(snapshot) = prev.checkpoint.take().filter(|c| c.matches(arcs, keys, sources)) else {
            return (0, 0);
        };
        let resume = (snapshot.start, snapshot.inspected.len());
        // Only reuse beam decisions at a closed boundary. A longer edge
        // could otherwise leave an extension waiting in the new suffix.
        let mut reach = 0;
        for (i, (new, old)) in self.latin.iter().zip(&prev.latin).enumerate() {
            if new != old {
                break;
            }
            for w in new {
                reach = reach.max(w.end);
            }
            for edge in &prev.edges[i] {
                reach = reach.max(edge.end);
            }
            if reach == i + 1 {
                self.replay = reach;
            }
        }
        self.terms = prev.terms;
        self.labels = prev.labels;
        self.edges = prev.edges;
        self.edges.extend_from_slice(&snapshot.frontier);
        self.words.clone_from(&snapshot.words);
        self.singles.clone_from(&snapshot.singles);
        self.checkpoint = Some(snapshot);

        resume
    }

    /// Keep only completed rows. Drop temporary lookups and all data from
    /// later walks, which the next edit may invalidate.
    pub fn saved_prefix(mut self) -> Option<Self> {
        let cut = self.checkpoint.as_ref()?;
        self.terms.truncate(cut.terms);
        self.labels.truncate(cut.labels);
        self.edges.truncate(cut.start);
        self.latin.truncate(cut.start);
        for edge in self.edges.iter_mut().flatten() {
            edge.index = HashMap::default();
        }
        Some(self)
    }

    // A single flat table avoids allocating a separate vector for each glyph.
    pub fn starting_at(&self, glyph: &Glyph) -> impl Iterator<Item = u32> + '_ {
        let mut term = glyph.term;
        std::iter::from_fn(move || {
            let id = term?;
            term = self.terms[id as usize].previous;
            Some(id)
        })
    }

    pub fn label(&self, term: u32, step: usize) -> Label {
        self.labels[self.terms[term as usize].first_label as usize + step]
    }
    pub fn term(&self, term: u32) -> &Term {
        &self.terms[term as usize]
    }

    /// Adds a word along `path` (start position and edge number of each syllable).
    fn add_term(&mut self, path: &[(usize, usize)], glyphs: &[u32], prior: f32) {
        let id = self.terms.len() as u32;
        let first_label = self.labels.len() as u32;
        for (&(start, edge), &glyph) in path.iter().zip(glyphs) {
            self.labels.push(Label { end: self.edges[start][edge].end as u32, glyph });
        }
        let first = &mut self.edges[path[0].0][path[0].1].glyphs[glyphs[0] as usize];
        let previous = first.term.replace(id);
        self.terms.push(Term { previous, first_label, length: path.len() as u32, prior });
        first.best_start = first.best_start.max(prior / path.len() as f32);
    }

    fn add_learned(&mut self, keys: &str, start: usize, arcs: &[Vec<Arc<'_>>], sources: &Sources<'_>) {
        let memory = sources.memory;
        for end in start + 1..=(start + memory.longest()).min(keys.len()) {
            'entry: for learned in memory.get(&keys[start..end]) {
                if learned.text.is_ascii() || learned.splits.len() < 2 {
                    continue;
                }
                let (mut at, mut path) = (start, Vec::new());
                for &split in &learned.splits {
                    let to = start + usize::from(split);
                    let Some(edge) = arcs[at].iter().position(|a| a.end == to) else { continue 'entry };
                    path.push((at, edge));
                    at = to;
                }
                let mut glyphs = Vec::new();
                for (&(at, edge), c) in path.iter().zip(learned.text.chars()) {
                    let Some(id) = sources.lexicon.chars().iter().position(|&x| x == c) else {
                        continue 'entry;
                    };
                    glyphs.push(self.edges[at][edge].glyph(id as CharId, sources, f32::NEG_INFINITY, 0.0));
                }
                self.add_term(&path, &glyphs, -6.0 + (learned.count as f32).ln().min(2.0));
            }
        }
    }
}

impl Edge {
    fn glyph(&mut self, id: CharId, sources: &Sources<'_>, log_count: f32, penalty: f32) -> u32 {
        let glyphs = &mut self.glyphs;
        let i = *self.index.entry(id).or_insert_with(|| {
            glyphs.push(Glyph {
                char: sources.lexicon.chars()[id as usize],
                token: sources.tokens[id as usize],
                log_count,
                penalty,
                term: None,
                best_start: f32::NEG_INFINITY,
            });
            (glyphs.len() - 1) as u32
        });
        let g = &mut self.glyphs[i as usize];
        g.log_count = g.log_count.max(log_count);
        g.penalty = g.penalty.min(penalty);
        i
    }
}

/// Walks the dictionary and the syllable graph together, so only real words branch.
struct Walk<'a, 'b> {
    lattice: &'a mut Lattice,
    sources: &'a Sources<'b>,
    arcs: &'a [Vec<Arc<'b>>],
    end: usize,
    path: Vec<(usize, usize)>,
    branches: [usize; 33],
    inspected: &'a mut usize,
}

impl Walk<'_, '_> {
    fn visit(&mut self, node: u32, at: usize, penalty: f32) {
        *self.inspected = (*self.inspected).max(at + 1);
        let arcs = self.arcs;
        let lexicon = self.sources.lexicon;
        for (e, arc) in arcs[at].iter().enumerate() {
            *self.inspected = (*self.inspected).max(arc.end);
            self.path.push((at, e));
            let depth = self.path.len();
            for (child, extra) in lexicon.follow(node, &arc.form.readings) {
                let penalty = penalty + extra;
                for word in lexicon.words(child, depth) {
                    if depth == 1 && arc.form.partial && word.log_frequency <= COMMON {
                        break;
                    }
                    self.add(&word, penalty);
                }
                if arc.end < self.end
                    && depth < 32
                    && self.branches[depth] < MAX_BRANCHES
                    && lexicon.has_children(child)
                {
                    self.branches[depth] += 1;
                    self.visit(child, arc.end, penalty);
                }
            }
            self.path.pop();
        }
    }

    fn add(&mut self, word: &crate::lexicon::Word<'_>, penalty: f32) {
        let (sources, lattice) = (self.sources, &mut *self.lattice);
        let stats = &sources.lexicon.stats;
        let depth = self.path.len();
        let first = self.path[0].0;
        let last = lattice.edges[self.path[depth - 1].0][self.path[depth - 1].1].end;
        if first == 0 {
            let cost: f32 = self.path.iter().map(|&(s, e)| lattice.edges[s][e].cost).sum();
            let prefix = Prefix {
                text: word.chars().map(|c| sources.lexicon.chars()[c as usize]).collect(),
                first: word.chars().next().and_then(|c| sources.tokens[c as usize]),
                splits: self.path.iter().map(|&(s, e)| lattice.edges[s][e].end as u8).collect(),
                score: word.log_frequency + depth as f32 - cost - penalty,
            };
            if depth == 1 { &mut lattice.singles } else { &mut lattice.words }.push(prefix);
        }
        if depth == 1 {
            let id = word.chars().next().unwrap();
            if word.log_frequency > 0.0 && sources.tokens[id as usize].is_some() {
                let (start, edge) = self.path[0];
                lattice.edges[start][edge].glyph(id, sources, word.log_frequency, penalty);
            }
            return;
        }
        // A word that is the whole input is measured against single characters, with one average
        // entry added so that names without a frequency are possible.
        let prior = if first == 0 && last == self.end {
            (word.log_frequency.exp_m1() + stats.mean).ln() - stats.characters
        } else {
            word.log_frequency - stats.total
        };
        let mut glyphs = [0u32; 32];
        for ((id, &(start, edge)), slot) in word.chars().zip(&self.path).zip(&mut glyphs) {
            *slot = lattice.edges[start][edge].glyph(id, sources, f32::NEG_INFINITY, penalty);
        }
        lattice.add_term(&self.path, &glyphs[..depth], prior - penalty);
    }
}

fn latin_edge(end: usize, text: String, prior: f32, cost: f32, model: &dyn LanguageModel) -> LatinEdge {
    let mut tokens = Vec::with_capacity(text.len());
    model.tokenize(&text, &mut tokens);
    LatinEdge { end, text, tokens, prior, cost }
}

fn find_latin(
    raw: &str,
    lower: &str,
    inside: &[bool],
    sources: &Sources<'_>,
    model: &dyn LanguageModel,
) -> Vec<Vec<LatinEdge>> {
    let bytes = raw.as_bytes();
    (0..raw.len())
        .map(|start| {
            let mut out: Vec<LatinEdge> = Vec::new();
            let after_letter = start > 0 && bytes[start - 1] != b'\'';
            let mut add = |length: usize, spelling: &str, kind: Kind, nearby: bool| {
                let typed = &raw[start..start + length];
                let capitals = typed.bytes().any(|b| b.is_ascii_uppercase());
                let end = crate::scheme::skip_separators(bytes, start + length);
                let prior = latin_prior(kind, nearby);
                let syllables = sources.scheme.cost(&lower[start..start + length]);
                // Two letters are often initials, so both readings stay in reach. Three hardly ever
                // are: `mac` is not short for three syllables.
                let initials = syllables > 1.5 * length as f32;
                let cost = match length {
                    2 => syllables - 1.0,
                    3 if initials => 1.0,
                    3 => syllables - 1.0,
                    _ => syllables.min(length as f32 / 2.0),
                };
                let cost = if capitals || cost.is_infinite() { 1.0 } else { cost.max(1.0) };
                // Real Pinyin needs a good reason to be read as an ordinary word.
                let doubt = match kind {
                    Kind::Ordinary if syllables <= length as f32 && !capitals => 3.0,
                    _ if after_letter && length == 2 && !capitals => 1.0,
                    _ => 0.0,
                };
                let doubt = doubt + if inside[start] && !capitals { SPLIT_SYLLABLE } else { 0.0 };
                if capitals && out.iter().any(|w| w.end == end) {
                    return;
                }
                let text =
                    if capitals && typed != spelling && typed.bytes().skip(1).any(|b| b.is_ascii_uppercase())
                    {
                        typed.to_string()
                    } else {
                        spelling.to_owned()
                    };
                out.push(latin_edge(end, text, prior - doubt, cost, model));
            };
            // A project name on screen can be new to every dictionary. Do not
            // promote arbitrary ordinary Pinyin from context to a personal word.
            for (i, &word) in sources.nearby.iter().enumerate() {
                let Some(key) = lower[start..].get(..word.len()) else { continue };
                if key.eq_ignore_ascii_case(word)
                    && !sources.nearby[..i].iter().any(|w| w.eq_ignore_ascii_case(word))
                    && !sources.latin.contains(key)
                    && sources.scheme.cost(key) > key.len() as f32
                {
                    add(word.len(), word, Kind::Personal, true);
                }
            }
            sources.latin.prefixes(&lower[start..], |length, word| {
                let nearby =
                    sources.nearby.iter().any(|w| w.eq_ignore_ascii_case(&lower[start..start + length]));
                add(length, &word.text, word.kind, nearby);
            });
            // The last word may be unfinished: `javasc` for JavaScript.
            let typed = &lower[start..];
            if (COMPLETE_FROM..MAX_WORD).contains(&typed.len()) && !out.iter().any(|w| w.end == raw.len()) {
                let mut left = 2;
                sources.latin.completions(typed, |word| {
                    if left > 0 && !out.iter().any(|w| w.end == raw.len() && w.text == word.text) {
                        left -= 1;
                        let syllables = sources.scheme.cost(typed);
                        let doubt = if syllables <= typed.len() as f32 { 4.0 } else { 1.0 };
                        let prior = latin_prior(word.kind, false) - doubt;
                        let cost =
                            if syllables.is_finite() { (syllables - 1.0).clamp(1.0, 3.0) } else { 1.5 };
                        out.push(latin_edge(raw.len(), word.text.clone(), prior, cost, model));
                    }
                });
            }
            // A capital letter starts a Latin word even if no list has it.
            if bytes[start].is_ascii_uppercase() && (start == 0 || !bytes[start - 1].is_ascii_uppercase()) {
                let run = bytes[start..].iter().take_while(|b| b.is_ascii_uppercase()).count();
                let end = crate::scheme::skip_separators(bytes, start + run);
                if !out.iter().any(|w| w.end == end) {
                    let text = raw[start..start + run].to_string();
                    out.push(latin_edge(end, text, UNLISTED.0, 1.0 + run as f32, model));
                }
            }
            out
        })
        .collect()
}

/// Marks positions in the middle of a complete syllable that can be reached from the start: the
/// `n` of `yong`. A Latin word seldom starts there.
fn inside_syllable(arcs: &[Vec<Arc<'_>>]) -> Vec<bool> {
    let mut reached = vec![false; arcs.len() + 1];
    let mut inside = vec![false; arcs.len() + 1];
    reached[0] = true;
    for i in 0..arcs.len() {
        if !reached[i] {
            continue;
        }
        for a in arcs[i].iter().filter(|a| !a.form.partial) {
            reached[a.end] = true;
            inside[i + 1..a.end].fill(true);
        }
    }
    inside
}

fn reachable(arcs: &[Vec<Arc<'_>>], latin: &[Vec<LatinEdge>]) -> Vec<bool> {
    let mut seen = vec![false; arcs.len() + 1];
    seen[0] = true;
    for i in 0..arcs.len() {
        if seen[i] {
            arcs[i].iter().for_each(|a| seen[a.end] = true);
            latin[i].iter().for_each(|w| seen[w.end] = true);
        }
    }
    seen
}

/// Adds words that no list has, where the input cannot be read without them: `xremap`, `nuiro`.
fn add_unlisted(
    raw: &str,
    arcs: &[Vec<Arc<'_>>],
    inside: &[bool],
    latin: &mut [Vec<LatinEdge>],
    sources: &Sources<'_>,
    model: &dyn LanguageModel,
) {
    let end = raw.len();
    // A lone final initial after complete syllables normally starts the next
    // syllable. Do not run speculative Latin inference on every such keystroke.
    let whole = |a: &&Arc<'_>| !a.form.partial || a.end == end;
    let mut from_start = vec![false; end + 1];
    let mut to_end = vec![false; end + 1];
    (from_start[0], to_end[end]) = (true, true);
    for i in 0..end {
        if from_start[i] {
            arcs[i].iter().filter(whole).for_each(|a| from_start[a.end] = true);
            latin[i].iter().for_each(|w| from_start[w.end] = true);
        }
    }
    if from_start[end] {
        return;
    }
    for i in (0..end).rev() {
        to_end[i] =
            arcs[i].iter().filter(whole).any(|a| to_end[a.end]) || latin[i].iter().any(|w| to_end[w.end]);
    }
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for start in (0..end).filter(|&s| from_start[s] && !inside[s]) {
        for stop in (start + 3..=(start + MAX_WORD).min(end)).filter(|&e| to_end[e]) {
            if raw.as_bytes()[start..stop].iter().all(u8::is_ascii_alphabetic) {
                spans.push((start, stop));
            }
        }
    }
    spans.sort_by_key(|&(s, e)| (e - s, std::cmp::Reverse(s)));
    let shortest = spans.first().map_or(0, |s| s.1 - s.0);
    // What Pinyin leaves over may be only the end of the word: `iro` of `nuiro`. If it is long
    // enough to be a word itself, as in `yong|vinput`, the letters around it are Pinyin.
    let extra = if shortest <= 3 { 3 } else { 0 };
    for &(start, stop) in spans.iter().take_while(|s| s.1 - s.0 <= shortest + extra).take(MAX_UNLISTED) {
        let text = &raw[start..stop];
        let prior = UNLISTED.0 + UNLISTED.1 * text.len() as f32;
        let cost = sources.scheme.cost(&text.to_ascii_lowercase()) - 1.0;
        let cost = if cost.is_finite() { cost.max(1.0) } else { 2.0 };
        latin[start].push(latin_edge(stop, text.into(), prior, cost, model));
    }
}
