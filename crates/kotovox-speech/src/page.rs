//! The text of all guesses at once, as a tree, and the language model's view of it.
//!
//! Guesses share their beginnings, so most of what the model has read for one is good for all.
//! It reads a passage only when somebody asks what could follow.

use kotovox_core::context::{Features, WINDOW};
use kotovox_core::lm::{LanguageModel, State, Token};
use std::collections::{HashMap, HashSet};

/// A place in the text: everything up to and including one character.
pub type Place = u32;
/// The end of the text before the cursor.
pub const START: Place = 0;
/// Characters that a new beginning keeps above the place where all guesses part.
const KEPT: usize = 24;
/// Assumed for characters the model has never seen.
const UNKNOWN: f32 = -12.0;

struct Node {
    parent: Place,
    char: char,
    depth: u32,
    state: Option<State>,
}

/// The tree, and the reader if there is one.
pub struct Page<'a> {
    nodes: Vec<Node>,
    index: HashMap<(Place, char), Place>,
    reader: Option<&'a mut dyn LanguageModel>,
    before: &'a str,
    /// States used since the reader last began, and how many it can hold.
    used: usize,
    capacity: usize,
    unread: bool,
    tokens: Vec<Token>,
    scores: Vec<f32>,
}

impl<'a> Page<'a> {
    /// Starts after the text before the cursor.
    pub fn new(before: &'a str, mut reader: Option<&'a mut dyn LanguageModel>) -> Self {
        let capacity = reader.as_ref().map_or(0, |r| r.search_capacity());
        let state = reader.as_mut().map(|r| r.begin(before, capacity));
        let root = Node { parent: START, char: before.chars().next_back().unwrap_or('\n'), depth: 0, state };
        Self {
            nodes: vec![root],
            index: HashMap::new(),
            reader,
            before,
            used: 0,
            capacity,
            unread: false,
            tokens: Vec::new(),
            scores: Vec::new(),
        }
    }

    /// Whether anybody reads along.
    pub fn is_read(&self) -> bool {
        self.reader.is_some()
    }

    /// Use exactly the prefix before this proposed name. Other hypotheses and
    /// any text after the name must not leak into the decision.
    pub(crate) fn features(&self, place: Place) -> Option<Features> {
        let reader = self.reader.as_deref()?;
        let mut from = place;
        for _ in 0..WINDOW {
            if from == START {
                break;
            }
            from = self.parent(from);
        }
        let mut text = if from == START { self.before.to_owned() } else { String::new() };
        text.push_str(&self.between(from, place));
        reader.prefix_features(&text, self.nodes[place as usize].state)
    }

    /// A replacement must not leave the first word of its own alias behind.
    /// Look only in the current transcript, never across the cursor.
    pub(crate) fn follows(&self, mut at: Place, prefix: &str) -> bool {
        for c in prefix.chars().rev().filter(|c| *c != ' ') {
            while at != START && self.last(at) == ' ' {
                at = self.parent(at);
            }
            if at == START || !self.last(at).eq_ignore_ascii_case(&c) {
                return false;
            }
            at = self.parent(at);
        }
        at == START || !self.last(at).is_ascii_alphanumeric()
    }

    /// The last character at a place, or the one before the cursor.
    pub fn last(&self, place: Place) -> char {
        self.nodes[place as usize].char
    }

    /// The place one character earlier.
    pub fn parent(&self, place: Place) -> Place {
        self.nodes[place as usize].parent
    }

    /// How many characters lead to a place.
    pub fn depth(&self, place: Place) -> usize {
        self.nodes[place as usize].depth as usize
    }

    /// Compare two already-read spellings that differ in a short span.
    /// Skip the shared suffix, then read the conditional character scores
    /// along the two branches back to their common parent. Never start a
    /// new search or use a score from an evicted state.
    pub(crate) fn contrast(&mut self, mut original: Place, mut alternative: Place) -> Option<f32> {
        if self.depth(original) != self.depth(alternative) || self.unread {
            return None;
        }
        while original != alternative && self.last(original) == self.last(alternative) {
            original = self.parent(original);
            alternative = self.parent(alternative);
        }
        let mut advantage = 0.;
        for _ in 0..4 {
            if original == alternative {
                return Some(advantage);
            }
            for (place, sign) in [(original, -1.), (alternative, 1.)] {
                let state = self.nodes[self.parent(place) as usize].state?;
                let c = self.last(place);
                let lm = self.reader.as_mut()?;
                let token = lm.token(c.encode_utf8(&mut [0; 4]))?;
                lm.log_probs(state, &[token], &mut self.scores);
                advantage += sign * self.scores.first()?;
            }
            original = self.parent(original);
            alternative = self.parent(alternative);
        }
        (original == alternative).then_some(advantage)
    }

    /// Writes one character.
    pub fn write(&mut self, place: Place, c: char) -> Place {
        *self.index.entry((place, c)).or_insert_with(|| {
            let depth = self.nodes[place as usize].depth + 1;
            self.nodes.push(Node { parent: place, char: c, depth, state: None });
            (self.nodes.len() - 1) as Place
        })
    }

    /// The characters after `from`, which must lie on the way to `to`.
    pub fn between(&self, from: Place, to: Place) -> String {
        let mut back = Vec::new();
        let mut at = to;
        while at != from && at != START {
            back.push(self.last(at));
            at = self.parent(at);
        }
        back.iter().rev().collect()
    }

    /// Asks the reader to look at a place before the next [`read`](Self::read). Fails for places
    /// that were left behind by [`make_room`](Self::make_room), and when there is no room at all.
    pub fn open(&mut self, place: Place) -> bool {
        let Some(reader) = &mut self.reader else { return true };
        let mut way = Vec::new();
        let mut at = place;
        let mut state = loop {
            let node = &self.nodes[at as usize];
            match node.state {
                Some(state) => break state,
                None if at == START => return false,
                None => way.push(at),
            }
            at = node.parent;
        };
        if self.used + way.len() > self.capacity {
            return false;
        }
        for &at in way.iter().rev() {
            let node = &mut self.nodes[at as usize];
            state = reader.append(state, reader.token(node.char.encode_utf8(&mut [0; 4])));
            node.state = Some(state);
            self.used += 1;
            self.unread = true;
        }
        true
    }

    /// Reads all places opened since the last time.
    pub fn read(&mut self) {
        if let Some(reader) = &mut self.reader
            && std::mem::take(&mut self.unread)
        {
            reader.evaluate();
        }
    }

    /// How likely each character is at an opened place, in natural logs.
    pub fn likely(&mut self, place: Place, next: &[char], out: &mut Vec<f32>) {
        out.clear();
        let Some(reader) = &mut self.reader else { return out.resize(next.len(), 0.0) };
        let state = self.nodes[place as usize].state.expect("the place was not opened");
        self.tokens.clear();
        self.tokens.extend(next.iter().filter_map(|c| reader.token(c.encode_utf8(&mut [0; 4]))));
        reader.log_probs(state, &self.tokens, &mut self.scores);
        let mut scores = self.scores.iter();
        out.extend(next.iter().map(|c| match reader.token(c.encode_utf8(&mut [0; 4])) {
            Some(_) => *scores.next().unwrap(),
            None => UNKNOWN,
        }));
    }

    /// Ask for space before starting again close to where the guesses part.
    /// Rolling the context can evict the paths the next preview will read.
    /// The best guess comes first. Distant guesses may be left behind.
    pub fn make_room(&mut self, more: usize, guesses: &[Place]) {
        let Some(reader) = &mut self.reader else { return };
        if self.used + more <= self.capacity {
            return;
        }
        let Some(&best) = guesses.first() else { return };
        self.capacity = reader.extend_search();
        if self.used + more <= self.capacity {
            return;
        }
        // A restart uses the reader's initial reservation. The extension
        // applies only to the previous search.
        self.capacity = reader.search_capacity();
        let shared = guesses.iter().fold(best, |a, &b| self.shared(a, b));
        let mut base = (0..KEPT).fold(shared, |at, _| self.parent(at));
        loop {
            let way = self.way(base, best);
            if way.len() <= KEPT || self.below(base, guesses) + more <= self.capacity {
                break;
            }
            base = way[way.len() / 2];
        }
        let text = format!("{}{}", self.before, self.between(START, base));
        self.nodes.iter_mut().for_each(|n| n.state = None);
        let reader = self.reader.as_mut().unwrap();
        self.nodes[base as usize].state = Some(reader.begin(&text, self.capacity));
        (self.used, self.unread) = (0, false);
    }

    /// The places from one to another further up, last first.
    fn way(&self, from: Place, to: Place) -> Vec<Place> {
        let up = |&at: &Place| Some(self.parent(at));
        std::iter::successors(Some(to), up).take_while(|&at| at != from && at != START).collect()
    }

    /// How many places lie between one and the guesses that come after it.
    fn below(&self, base: Place, guesses: &[Place]) -> usize {
        let mut seen = HashSet::new();
        for &guess in guesses {
            let way = self.way(base, guess);
            if way.last().is_none_or(|&first| self.parent(first) == base) {
                seen.extend(way);
            }
        }
        seen.len()
    }

    fn shared(&self, mut a: Place, mut b: Place) -> Place {
        while a != b {
            if self.nodes[a as usize].depth < self.nodes[b as usize].depth {
                std::mem::swap(&mut a, &mut b);
            }
            a = self.parent(a);
        }
        a
    }
}
