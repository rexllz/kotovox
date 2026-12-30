//! Latin words inside other text: English, product names, commands and identifiers.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// How strongly a word is expected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A general English dictionary entry.
    Ordinary,
    /// A technical name with a stronger prior and support for prefix completion.
    Technical,
    /// Added by the user, or seen near the cursor.
    Personal,
}

#[derive(Clone, Debug)]
/// A spelling retained with its original capitalization.
pub struct LatinWord {
    /// Spelling displayed in the candidate list.
    pub text: String,
    /// Source used to set the search prior.
    pub kind: Kind,
}

/// Words by their lower-case letters, sorted so that all prefixes of the input are found quickly.
#[derive(Default)]
pub struct LatinWords {
    keys: Arc<[(String, Vec<LatinWord>)]>,
    personal: BTreeMap<String, Vec<LatinWord>>,
    explicit: BTreeSet<String>,
}

/// Maximum Latin word length in ASCII letters.
pub const MAX_WORD: usize = 24;

/// Whether a spelling can be matched by the typing frontend.
pub fn acceptable(word: &str) -> bool {
    (2..=MAX_WORD).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_alphabetic())
}

impl LatinWords {
    /// Reads `word[<TAB>weight]` lines. Weight 1 marks a technical term.
    pub fn parse(list: &str) -> Self {
        let mut map: HashMap<String, Vec<LatinWord>> = HashMap::new();
        for line in list.lines() {
            let (word, weight) = line.split_once('\t').unwrap_or((line, "0"));
            let kind = if weight == "0" { Kind::Ordinary } else { Kind::Technical };
            // Two-letter words clash with abbreviations too often unless they are technical.
            if acceptable(word) && (word.len() > 2 || kind != Kind::Ordinary) {
                add(&mut map, word, kind);
            }
        }
        let mut keys: Vec<_> = map.into_iter().collect();
        keys.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Self { keys: keys.into(), ..Self::default() }
    }

    /// Share only the immutable dictionary with fields that cannot signal privacy.
    pub(crate) fn builtins(&self) -> Self {
        Self { keys: self.keys.clone(), personal: BTreeMap::new(), explicit: BTreeSet::new() }
    }

    /// Register an explicit name that survives deletion of a learned choice.
    pub fn add_personal(&mut self, word: &str) {
        if acceptable(word) && self.explicit.insert(word.into()) {
            self.add_learned(word);
        }
    }

    pub(crate) fn add_learned(&mut self, word: &str) {
        let forms = self.personal.entry(word.to_ascii_lowercase()).or_default();
        if !forms.iter().any(|w| w.text == word) {
            forms.push(LatinWord { text: word.into(), kind: Kind::Personal });
        }
    }

    pub(crate) fn refresh_learned<'a>(&mut self, words: impl Iterator<Item = &'a str>) {
        self.personal.clear();
        let explicit = std::mem::take(&mut self.explicit);
        for word in &explicit {
            self.add_learned(word);
        }
        self.explicit = explicit;
        words.for_each(|w| self.add_learned(w));
    }

    fn dictionary_entries(&self, key: &str) -> Option<&[LatinWord]> {
        let index = self.keys.binary_search_by(|(k, _)| k.as_str().cmp(key)).ok()?;
        Some(&self.keys[index].1)
    }

    /// Whether the word is in any list, in any case.
    pub fn contains(&self, word: &str) -> bool {
        let key = word.to_ascii_lowercase();
        self.personal.contains_key(&key) || self.dictionary_entries(&key).is_some()
    }

    /// Require independent evidence from the built-in list. An earlier
    /// edit or a nearby spelling cannot give itself more weight.
    pub(crate) fn is_technical(&self, word: &str) -> bool {
        self.dictionary_entries(&word.to_ascii_lowercase())
            .is_some_and(|entries| entries.iter().any(|w| w.kind == Kind::Technical))
    }

    /// Exclude ordinary prose. Interior capitals and initialisms can mark technical
    /// spellings even when the dictionary knows the lowercase word.
    pub(crate) fn likely_name(&self, word: &str) -> bool {
        let key = word.to_ascii_lowercase();
        word.bytes().skip(1).any(|b| b.is_ascii_uppercase())
            || self.personal.contains_key(&key)
            || !self
                .dictionary_entries(&key)
                .is_some_and(|entries| entries.iter().all(|w| w.kind == Kind::Ordinary))
    }

    /// Technical terms, in alphabetical order.
    pub fn technical(&self) -> impl Iterator<Item = &str> {
        let words = self.keys.iter().flat_map(|(_, w)| w);
        words.filter(|w| w.kind == Kind::Technical).map(|w| w.text.as_str())
    }

    /// Sum of built-in and personal key counts, including keys shared by both.
    pub fn len(&self) -> usize {
        self.keys.len() + self.personal.len()
    }
    /// Whether both word lists are empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Calls `found(length, word)` for every word that starts `input` (lower case).
    pub fn prefixes(&self, input: &str, mut found: impl FnMut(usize, &LatinWord)) {
        let mut range = 0..self.keys.len();
        for end in 1..=input.len().min(MAX_WORD) {
            if !input.as_bytes()[end - 1].is_ascii_alphabetic() {
                break;
            }
            let prefix = &input[..end];
            let tail = &self.keys[range.clone()];
            let low = range.start + tail.partition_point(|(k, _)| k.as_str() < prefix);
            let high = low + self.keys[low..range.end].partition_point(|(k, _)| k.starts_with(prefix));
            range = low..high;
            let personal = self.personal.get(prefix);
            personal.into_iter().flatten().for_each(|w| found(end, w));
            if let Some((_, words)) = self.keys[range.clone()].first().filter(|(k, _)| k == prefix) {
                let shadowed = |w: &&LatinWord| !personal.is_some_and(|p| p.iter().any(|p| p.text == w.text));
                words.iter().filter(shadowed).for_each(|w| found(end, w));
            }
            if range.is_empty() && self.personal.is_empty() {
                break;
            }
        }
    }

    /// Calls `found` for technical and personal words that `typed` (lower case) begins but does
    /// not finish. Ordinary English is left out: it would offer far too much.
    pub fn completions(&self, typed: &str, mut found: impl FnMut(&LatinWord)) {
        let low = self.keys.partition_point(|(k, _)| k.as_str() <= typed);
        let listed = self.keys[low..].iter().take_while(|(k, _)| k.starts_with(typed));
        use std::ops::Bound::{Excluded, Unbounded};
        let personal = self
            .personal
            .range::<str, _>((Excluded(typed), Unbounded))
            .take_while(|(k, _)| k.starts_with(typed));
        personal.flat_map(|(_, w)| w).for_each(&mut found);
        listed.flat_map(|(_, w)| w).filter(|w| w.kind != Kind::Ordinary).for_each(found);
    }
}

fn add(map: &mut HashMap<String, Vec<LatinWord>>, word: &str, kind: Kind) {
    let forms = map.entry(word.to_ascii_lowercase()).or_default();
    match forms.iter_mut().find(|w| w.text == word) {
        Some(w) => w.kind = w.kind.max(kind),
        None => forms.push(LatinWord { text: word.into(), kind }),
    }
}

/// Words written in Latin letters in `text`, for boosting what is already on the screen.
pub fn words_in(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphabetic()).filter(|w| w.len() > 2 && acceptable(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_all_prefixes_with_personal_words_first() {
        let mut words = LatinWords::parse("con\nconfig\t1\nConfig\ncat\nis\nUI\t1\nbad word\n");
        words.add_personal("niri");
        words.add_personal("config");
        let find = |input: &str| {
            let mut all = Vec::new();
            words.prefixes(input, |n, w| all.push((n, w.text.clone(), w.kind)));
            all
        };
        let got = find("configs");
        assert_eq!(got[0], (3, "con".into(), Kind::Ordinary));
        assert_eq!(got[1], (6, "config".into(), Kind::Personal));
        assert_eq!(got[2], (6, "Config".into(), Kind::Ordinary));
        assert_eq!(got.len(), 3);
        assert_eq!(find("niri").len(), 1);
        assert_eq!(find("niri的"), find("niri"));
        assert_eq!(find("ui").len(), 1);
        assert!(find("is").is_empty());
        let mut all = Vec::new();
        words.completions("conf", |w| all.push(w.text.clone()));
        assert_eq!(all, ["config", "config"]);
        assert_eq!(words_in("用 niri 和 a Rust!").collect::<Vec<_>>(), ["niri", "Rust"]);
    }
}
