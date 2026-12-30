//! What the user taught us by choosing and correcting: a small text file, never sent anywhere.
//!
//! Typing choices are stored under their keys. A corrected dictation stores the two words and,
//! where available, a small local classifier for deciding when to prefer this correction.

use crate::context::{Features, Preference};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 4096;
/// Longer selections are sentences, not words worth remembering.
const MAX_SYLLABLES: usize = 8;
/// Marks what was heard. No key types it, so it never gets in the way of typing.
const HEARD: char = '~';
/// The longest part of a dictation that is remembered, in bytes.
const MAX_HEARD: usize = 64;

/// How much one correction says, and how much is needed to act on it. A word that sounds a bit
/// different may have been changed on purpose, so it takes two of those.
const SURE: u32 = 9;
const UNSURE: u32 = 4;
const ENOUGH: u32 = 8;
/// More evidence than this could not be outweighed any more.
const PLENTY: u32 = 24;

/// A word, and what speech recognition took it for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Misheard {
    /// The word in its proper spelling.
    pub meant: String,
    /// What was written instead, most recent first.
    pub heard: Vec<String>,
    /// Contextual votes for specific alternatives, indexed by their heard spelling.
    pub ranks: Vec<(String, Preference)>,
    /// Readings with at least twice the evidence needed for a correction.
    pub reinforced: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
/// One remembered mapping for a sequence of keys.
pub struct Learned {
    /// Committed spelling or characters.
    pub text: String,
    /// Where each syllable ends in the typed keys. One entry for a Latin word.
    pub splits: Vec<u8>,
    /// Number of confirmations, saturated at the largest representable count.
    pub count: u32,
    last: u64,
    rank: Option<Box<Preference>>,
}

#[derive(Default)]
/// Bounded choice history, in memory unless opened with a backing file.
pub struct Memory {
    path: Option<PathBuf>,
    entries: HashMap<String, Vec<Learned>>,
    size: usize,
    clock: u64,
    dirty: bool,
    longest: usize,
}

impl Memory {
    /// Reads the file. A missing file is an empty memory; damaged lines are ignored.
    pub fn open(path: &Path) -> Self {
        let mut memory = Self { path: Some(path.into()), ..Default::default() };
        for line in std::fs::read_to_string(path).unwrap_or_default().lines() {
            let mut fields = line.split('\t');
            let (Some(keys), Some(text), Some(splits), Some(count)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let splits: Option<Vec<u8>> = match splits {
                "" => Some(Vec::new()),
                _ => splits.split(',').map(|s| s.parse().ok()).collect(),
            };
            let (Some(splits), Ok(count)) = (splits, count.parse()) else { continue };
            if count > 0 && valid(keys, text, &splits) {
                memory.insert(keys, text, &splits, count);
                if let Some(heard) = keys.strip_prefix(HEARD)
                    && let Some(rank) = fields.next().and_then(Preference::decode)
                    // Older versions mistook repeated capitalization for a reversal.
                    // Keep the spelling and count, but discard the contradictory votes.
                    && !(rank.contested() && heard.eq_ignore_ascii_case(text))
                    && let Some(entry) = memory.entries.get_mut(keys).and_then(|l| l.first_mut())
                {
                    entry.rank = Some(Box::new(rank));
                }
            }
        }
        memory.dirty = false;
        memory
    }

    /// Remembers that `keys` meant `text`. Returns false if it is not worth remembering.
    pub fn learn(&mut self, keys: &str, text: &str, splits: &[u8]) -> bool {
        valid(keys, text, splits) && {
            self.insert(keys, text, splits, 1);
            true
        }
    }

    /// Set an unconditional correction. A later direct assignment replaces it.
    pub fn mishear(&mut self, heard: &str, meant: &str, sure: bool) -> bool {
        let keys = format!("{HEARD}{}", heard.to_lowercase());
        if !valid(&keys, meant, &[]) {
            return false;
        }
        self.remove(&format!("{HEARD}{}", meant.to_lowercase()), heard);
        self.remember_pair(&keys, meant, sure, None);
        true
    }

    pub(crate) fn correct(
        &mut self,
        heard: &str,
        meant: &str,
        sure: bool,
        context: Option<&Features>,
    ) -> bool {
        let keys = format!("{HEARD}{}", heard.to_lowercase());
        if !valid(&keys, meant, &[]) {
            return false;
        }
        let reverse = format!("{HEARD}{}", meant.to_lowercase());
        // A reverse edit confirms both uses. Even a stand-alone word can
        // be disambiguated by the field topic on the next turn.
        // Case-only edits share a lookup key. There is no distinct
        // reverse reading, so the latest spelling wins.
        if keys != reverse
            && let Some(entry) = self
                .entries
                .get_mut(&reverse)
                .and_then(|entries| entries.iter_mut().find(|e| e.text.eq_ignore_ascii_case(heard)))
            && (entry.count >= ENOUGH || entry.rank.is_some() || context.is_some())
        {
            let rank = entry.rank.get_or_insert_with(Box::default);
            if let Some(context) = context {
                rank.observe(context, false);
            } else {
                rank.oppose();
            }
            self.clock += 1;
            entry.last = self.clock;
            self.dirty = true;
            return true;
        }
        self.remove(&reverse, heard);
        self.remember_pair(&keys, meant, sure, context);
        true
    }

    fn remember_pair(&mut self, keys: &str, meant: &str, sure: bool, context: Option<&Features>) {
        // Something can only have been meant as one word. The last correction counts.
        let list = self.entries.get(keys).into_iter().flatten();
        let others: Vec<_> = list.filter(|e| e.text != meant).map(|e| e.text.clone()).collect();
        others.iter().for_each(|other| {
            self.remove(keys, other);
        });
        self.insert(keys, meant, &[], if sure { SURE } else { UNSURE });
        if let Some(e) = self.entries.get_mut(keys).and_then(|list| list.first_mut()) {
            e.count = e.count.min(PLENTY);
            if let Some(context) = context {
                e.rank.get_or_insert_with(Box::default).observe(context, true);
            }
        }
    }

    /// Do not teach an uncertain or explicitly disputed spelling to the acoustic scorer.
    pub(crate) fn confirmed(&self, heard: &str, meant: &str) -> bool {
        self.get(&format!("{HEARD}{}", heard.to_lowercase()))
            .iter()
            .any(|e| e.text == meant && e.count >= ENOUGH && e.rank.as_ref().is_none_or(|p| !p.contested()))
    }

    /// Takes note of text that was sent as it had been heard. What it contains is less likely to
    /// be a mistake. The text is made by `searchable`, and none of it is stored.
    pub(crate) fn heard_right(&mut self, text: &str) {
        let folded = text.to_ascii_lowercase();
        let mut changed = false;
        for (keys, list) in &mut self.entries {
            let Some(heard) = keys.strip_prefix(HEARD) else { continue };
            if folded.contains(&crate::revision::searchable(heard)) {
                // Once both uses were confirmed, leaving the literal spelling
                // alone is no evidence against the name in another context.
                for e in list.iter_mut().filter(|e| !e.rank.as_ref().is_some_and(|p| p.contested())) {
                    // Submitting the requested capitalization is a successful
                    // prediction, even though its lookup key is identical.
                    if e.text.eq_ignore_ascii_case(heard)
                        && text.contains(&crate::revision::searchable(&e.text))
                    {
                        continue;
                    }
                    e.count -= 1;
                    changed = true;
                }
                list.retain(|e| e.count > 0);
            }
        }
        if changed {
            self.entries.retain(|_, list| !list.is_empty());
            self.size = self.entries.values().map(Vec::len).sum();
            self.dirty = true;
        }
    }

    /// Words that were misheard, most recent first.
    pub fn misheard(&self, limit: usize) -> Vec<Misheard> {
        let pairs = self.entries.iter().filter_map(|(keys, list)| Some((keys.strip_prefix(HEARD)?, list)));
        let mut pairs: Vec<_> = pairs
            .flat_map(|(heard, list)| list.iter().map(move |e| (e, heard)))
            .filter(|(e, _)| e.count >= ENOUGH)
            .collect();
        pairs.sort_unstable_by_key(|(e, _)| std::cmp::Reverse(e.last));
        let mut words = Vec::<Misheard>::new();
        for (e, heard) in pairs.into_iter().take(limit) {
            let word = match words.iter_mut().find(|w| w.meant == e.text) {
                Some(word) => word,
                None => {
                    words.push(Misheard { meant: e.text.clone(), ..Misheard::default() });
                    words.last_mut().unwrap()
                }
            };
            word.heard.push(heard.into());
            // Do not add up unrelated one-off spellings. The same reading
            // must recur, and accepting it literally can lower its support.
            if e.count >= 2 * ENOUGH {
                word.reinforced.push(heard.into());
            }
            if let Some(profile) = e.rank.as_deref() {
                word.ranks.push((heard.into(), profile.clone()));
            }
        }
        words
    }

    /// Chinese words that were chosen by hand, most recent first.
    pub fn chosen_words(&self, limit: usize) -> Vec<String> {
        let first = self.entries.iter().filter(|(k, _)| !k.starts_with(HEARD)).filter_map(|(_, l)| l.first());
        let mut words: Vec<_> = first.filter(|e| (2..=4).contains(&e.splits.len())).collect();
        words.sort_unstable_by_key(|e| std::cmp::Reverse(e.last));
        words.iter().take(limit).map(|e| e.text.clone()).collect()
    }

    fn insert(&mut self, keys: &str, text: &str, splits: &[u8], count: u32) {
        self.clock += 1;
        self.dirty = true;
        self.longest = self.longest.max(keys.len());
        let list = self.entries.entry(keys.into()).or_default();
        if let Some(e) = list.iter_mut().find(|e| e.text == text) {
            e.count = e.count.saturating_add(count);
            e.last = self.clock;
            e.splits = splits.into();
        } else {
            list.push(Learned {
                text: text.into(),
                splits: splits.into(),
                count,
                last: self.clock,
                rank: None,
            });
            self.size += 1;
        }
        // The newest choice wins, so a single correction is enough.
        list.sort_by_key(|e| std::cmp::Reverse(e.last));
        if self.size > MAX_ENTRIES {
            self.drop_oldest(MAX_ENTRIES / 8);
        }
    }

    fn drop_oldest(&mut self, count: usize) {
        let mut ages: Vec<_> = self.entries.values().flatten().map(|e| e.last).collect();
        ages.sort_unstable();
        let limit = ages[count.min(ages.len() - 1)];
        self.entries.retain(|_, list| {
            list.retain(|e| e.last >= limit);
            !list.is_empty()
        });
        self.size = self.entries.values().map(Vec::len).sum();
    }

    /// Forgets a choice, and everything that was heard instead of this word. Reports whether there
    /// was anything to forget.
    pub fn forget(&mut self, keys: &str, text: &str) -> bool {
        let mut gone = self.remove(keys, text);
        let about = |meant: &str| meant == text || meant.split(' ').any(|word| word == text);
        let heard = self.entries.iter().filter(|(keys, _)| keys.starts_with(HEARD));
        let pairs = heard.flat_map(|(keys, list)| list.iter().map(move |e| (keys, &e.text)));
        let pairs: Vec<_> = pairs.filter(|p| about(p.1)).map(|(k, t)| (k.clone(), t.clone())).collect();
        for (heard, meant) in pairs {
            gone |= self.remove(&heard, &meant);
        }
        gone
    }

    /// Removes a single entry and reports whether it existed.
    fn remove(&mut self, keys: &str, text: &str) -> bool {
        let Some(list) = self.entries.get_mut(keys) else { return false };
        let before = list.len();
        list.retain(|e| e.text != text);
        let removed = before - list.len();
        if list.is_empty() {
            self.entries.remove(keys);
        }
        self.size -= removed;
        self.dirty |= removed > 0;
        removed > 0
    }

    /// Read choices for exact lowercase keys, most recent first.
    pub fn get(&self, keys: &str) -> &[Learned] {
        if keys.len() > self.longest {
            return &[];
        }
        self.entries.get(keys).map_or(&[], Vec::as_slice)
    }

    /// Learned words in Latin letters.
    pub fn latin_words(&self) -> impl Iterator<Item = &str> {
        let typed = self.entries.values().flatten().filter(|e| e.splits.len() == 1);
        typed.map(|e| e.text.as_str()).filter(|t| t.is_ascii())
    }

    /// Recent spellings first, with room for frequently confirmed older names.
    /// Only the most recent spelling of each key survives a change of case.
    pub fn speech_names(&self) -> Vec<String> {
        use std::cmp::Reverse;
        let mut names: Vec<_> = self
            .entries
            .values()
            .filter_map(|list| {
                list.iter().find(|e| e.splits.len() == 1 && crate::dictation::is_name(&e.text))
            })
            .collect();
        names.sort_unstable_by_key(|e| Reverse(e.last));
        let limit = crate::dictation::LEARNED;
        if names.len() > limit {
            names[limit / 2..].sort_unstable_by_key(|e| Reverse((e.count, e.last)));
        }
        names.into_iter().take(limit).map(|e| e.text.clone()).collect()
    }

    pub(crate) fn longest(&self) -> usize {
        self.longest
    }
    /// Total number of mappings across all input sequences.
    pub fn len(&self) -> usize {
        self.size
    }
    /// Whether no choices have been learned.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Writes changes, readable only by the user. The old file stays if anything fails.
    pub fn save(&mut self) -> std::io::Result<()> {
        let Some(path) = self.path.as_ref().filter(|_| self.dirty) else { return Ok(()) };
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let mut all: Vec<_> =
            self.entries.iter().flat_map(|(k, list)| list.iter().map(move |e| (k, e))).collect();
        all.sort_unstable_by_key(|(_, e)| e.last);
        crate::storage::replace(path, |file| {
            for (keys, e) in all {
                let splits: Vec<_> = e.splits.iter().map(u8::to_string).collect();
                write!(file, "{keys}\t{}\t{}\t{}", e.text, splits.join(","), e.count)?;
                if let Some(rank) = &e.rank {
                    write!(file, "\t{}", rank.encode())?;
                }
                writeln!(file)?;
            }
            Ok(())
        })?;
        self.dirty = false;
        Ok(())
    }
}

fn valid(keys: &str, text: &str, splits: &[u8]) -> bool {
    if let Some(heard) = keys.strip_prefix(HEARD) {
        let good = |t: &str| (2..=MAX_HEARD).contains(&t.len()) && !t.contains(char::is_control);
        return splits.is_empty() && good(heard) && good(text) && !heard.contains(HEARD);
    }
    let latin = splits.len() == 1 && crate::latin::acceptable(text) && text.eq_ignore_ascii_case(keys);
    !keys.is_empty()
        && keys.len() <= crate::MAX_INPUT
        && keys.bytes().all(|b| b.is_ascii_lowercase() || b == b'\'')
        && !text.is_empty()
        && !text.chars().any(char::is_control)
        && splits.len() <= MAX_SYLLABLES
        && splits.first() != Some(&0)
        && (latin || text.chars().count() == splits.len() && !text.is_ascii())
        && splits.is_sorted_by(|a, b| a < b)
        && splits.last().is_some_and(|&s| usize::from(s) == keys.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_saves_and_forgets() {
        let folder = crate::tests::workdir();
        let path = folder.join("memory.tsv");
        let mut m = Memory::open(&path);
        assert!(m.learn("nihao", "拟好", &[2, 5]));
        assert!(m.learn("nihao", "你好", &[2, 5]));
        assert!(m.learn("niri", "niri", &[4]));
        assert!(!m.learn("nihao", "你", &[2, 5]));
        assert!(!m.learn("nihao", "坏\t的", &[2, 5]));
        assert!(!m.learn("nihao", "你好", &[2, 4]));
        m.save().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let mut m = Memory::open(&path);
        assert_eq!(m.get("nihao").iter().map(|e| e.text.as_str()).collect::<Vec<_>>(), ["你好", "拟好"]);
        assert_eq!(m.len(), 3);
        assert!(m.forget("nihao", "你好") && !m.forget("nihao", "你好"));
        assert_eq!(m.get("nihao")[0].text, "拟好");
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn speech_names_favor_recent_and_frequent_choices_and_drop_forgotten_ones() {
        let mut memory = Memory::default();
        for _ in 0..5 {
            assert!(memory.learn("early", "Early", &[5]));
        }
        for c in ('a'..='z').flat_map(|a| ["a", "b", "z"].map(|b| format!("{b}{a}"))) {
            assert!(memory.learn(&format!("name{c}"), &format!("Name{c}"), &[6]));
        }
        memory.learn("namezz", "NameZZ", &[6]);
        memory.learn("nihao", "你好", &[2, 5]);
        let names = memory.speech_names();
        assert_eq!(names.len(), crate::dictation::LEARNED);
        assert_eq!(names[0], "NameZZ");
        assert!(names.contains(&"Early".into()));
        assert!(!names.contains(&"Namezz".into()) && !names.contains(&"你好".into()));
        assert!(memory.forget("early", "Early"));
        assert!(!memory.speech_names().contains(&"Early".into()));
    }

    #[test]
    fn repeat_capitalization_is_confirmation_and_a_later_style_replaces_it() {
        let dir = crate::tests::workdir();
        let path = dir.join("memory.tsv");
        let cue = Features::normalized([1.; crate::context::WIDTH]).unwrap();
        let mut memory = Memory::open(&path);
        for _ in 0..2 {
            assert!(memory.correct("hx", "Hx", true, Some(&cue)));
        }
        assert!(!memory.misheard(1)[0].ranks[0].1.contested());
        assert!(memory.misheard(1)[0].ranks[0].1.score(&cue) > 0.9);
        memory.save().unwrap();
        let mut memory = Memory::open(&path);
        for _ in 0..30 {
            memory.heard_right(" 用 Hx 开 发 ");
        }
        assert_eq!(memory.misheard(1)[0].meant, "Hx");
        assert!(memory.correct("Hx", "HX", true, Some(&cue)));
        assert_eq!(memory.misheard(2).len(), 1);
        assert_eq!(memory.misheard(1)[0].meant, "HX");
        for _ in 0..2 {
            memory.heard_right(" 用 hx 开 发 ");
        }
        assert!(memory.misheard(1).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn loading_an_old_case_conflict_keeps_the_spelling_but_drops_false_opposition() {
        let dir = crate::tests::workdir();
        let path = dir.join("memory.tsv");
        let cue = Features::normalized([1.; crate::context::WIDTH]).unwrap();
        let mut rank = Preference::default();
        rank.observe(&cue, true);
        rank.observe(&cue, false);
        let old = format!("~hx\tHx\t\t9\t{}\n", rank.encode());
        std::fs::write(&path, &old).unwrap();
        let mut m = Memory::open(&path);
        let words = m.misheard(1);
        assert_eq!(words[0].meant, "Hx");
        assert_eq!(words[0].heard, ["hx"]);
        assert!(words[0].ranks.is_empty());
        m.save().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
        assert!(m.correct("hx", "Hx", true, Some(&cue)));
        m.save().unwrap();
        assert!(!Memory::open(&path).misheard(1)[0].ranks[0].1.contested());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn context_stays_with_its_correction_across_reload_undo_and_forget() {
        let dir = crate::tests::workdir();
        let path = dir.join("memory.tsv");
        let cue = |at| {
            let mut values = [0.0; crate::context::WIDTH];
            values[at] = 1.0;
            Features::normalized(values).unwrap().with_meaning(values)
        };
        let (project, literal) = (cue(7), cue(2));
        let mut m = Memory::open(&path);
        assert!(m.correct("high tide", "HiTide", true, Some(&project)));
        m.save().unwrap();
        let mut m = Memory::open(&path);
        assert!(m.correct("HiTide", "high tide", true, Some(&literal)));
        for _ in 0..20 {
            m.heard_right(" high tide ");
        }
        m.save().unwrap();
        let mut m = Memory::open(&path);
        let words = m.misheard(8);
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].heard, ["high tide"]);
        let (heard, rank) = &words[0].ranks[0];
        assert_eq!(heard, "high tide");
        assert!(rank.score(&project) > 0.9 && rank.score(&literal) < -0.9);
        assert!(rank.contrast(&project).unwrap() > 0.9);
        assert!(rank.contrast(&literal).unwrap() < -0.9);
        assert!(m.forget("hitide", "HiTide"));
        m.save().unwrap();
        assert!(std::fs::read(&path).unwrap().is_empty());
        std::fs::write(&path, "~old name\tOldName\t\t9\n~half name\tHalfName\t\t10\tv1-ff\n").unwrap();
        let old = Memory::open(&path).misheard(8);
        assert_eq!(old.len(), 2);
        assert!(old.iter().all(|w| w.ranks.is_empty()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn restoring_words_without_a_prefix_keeps_a_contextual_pair() {
        let cue = Features::normalized([1.; crate::context::WIDTH]).unwrap();
        for with_context in [true, false] {
            let mut m = Memory::default();
            assert!(m.correct("rain bow", "RainBeau", true, with_context.then_some(&cue)));
            assert!(m.correct("RainBeau", "rain bow", true, (!with_context).then_some(&cue)));
            let words = m.misheard(8);
            assert_eq!(words.len(), 1);
            assert_eq!(words[0].meant, "RainBeau");
            let (_, rank) = &words[0].ranks[0];
            assert!(rank.contested());
            assert_eq!(rank.score(&cue).is_sign_positive(), with_context);
        }
    }

    #[test]
    fn corrections_are_kept_apart_from_typing() {
        let folder = crate::tests::workdir();
        let path = folder.join("memory.tsv");
        let mut m = Memory::open(&path);
        assert!(m.mishear("Code Box", "kotovox", true) && m.mishear("游览器", "浏览器", true));
        assert!(m.mishear("kodo", "kotovox", true));
        assert!(!m.mishear("a\tb", "ab", true) && !m.mishear("", "ab", true));
        m.learn("niri", "niri", &[4]);
        m.save().unwrap();
        let mut m = Memory::open(&path);
        std::fs::remove_dir_all(folder).unwrap();
        let word = |meant: &str, heard: &[&str]| Misheard {
            meant: meant.into(),
            heard: heard.iter().map(|h| h.to_string()).collect(),
            ranks: Vec::new(),
            reinforced: Vec::new(),
        };
        assert_eq!(m.misheard(9), [word("kotovox", &["kodo", "code box"]), word("浏览器", &["游览器"])]);
        assert_eq!(m.misheard(1).len(), 1);
        assert_eq!(m.latin_words().collect::<Vec<_>>(), ["niri"]);
        assert_eq!(m.speech_names(), ["niri"]);
        assert!(m.get("kodo").is_empty() && m.chosen_words(9).is_empty());
        // The last correction wins, also when it is the opposite one.
        m.mishear("kodo", "codo", true);
        assert_eq!(m.misheard(9)[0], word("codo", &["kodo"]));
        m.mishear("codo", "kodo", true);
        assert_eq!(m.misheard(9)[0], word("kodo", &["codo"]));
        assert_eq!(m.len(), 4);
    }

    #[test]
    fn support_for_an_earlier_edit_can_grow_and_fade_across_sessions() {
        let dir = crate::tests::workdir();
        let path = dir.join("memory.tsv");
        let mut m = Memory::open(&path);
        assert!(m.mishear("mist", "MistKit", true));
        assert!(m.mishear("miss", "MistKit", true));
        assert!(m.misheard(8)[0].reinforced.is_empty());
        assert!(m.mishear("MIST", "MistKit", true));
        m.save().unwrap();
        let mut m = Memory::open(&path);
        assert_eq!(m.misheard(8)[0].reinforced, ["mist"]);
        for _ in 0..3 {
            m.heard_right(" mist ");
        }
        assert!(m.misheard(8)[0].reinforced.is_empty());
        assert_eq!(m.misheard(8)[0].heard.len(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn doubtful_corrections_need_another_one_and_fade_when_the_word_is_used() {
        let mut m = Memory::default();
        m.mishear("nero", "niri", false);
        assert!(m.misheard(9).is_empty());
        m.mishear("nero", "niri", false);
        assert_eq!(m.misheard(9).len(), 1);
        m.heard_right(" 用 neroli 吧 ");
        assert_eq!(m.misheard(9).len(), 1);
        m.heard_right(" 用 nero 吧 ");
        assert!(m.misheard(9).is_empty());
        (0..9).for_each(|_| m.heard_right(" nero "));
        assert!(m.is_empty());
        (0..99).for_each(|_| assert!(m.mishear("sink", "sync", true)));
        (0..PLENTY).for_each(|_| m.heard_right(" sink "));
        assert!(m.is_empty());
    }

    #[test]
    fn words_chosen_by_hand_are_offered_to_speech() {
        let mut m = Memory::default();
        m.learn("xiancheng", "现成", &[4, 9]);
        m.learn("xiancheng", "线程", &[4, 9]);
        m.learn("de", "得", &[2]);
        m.learn("docker", "Docker", &[6]);
        assert_eq!(m.chosen_words(9), ["线程"]);
    }

    #[test]
    fn stays_small() {
        let mut m = Memory::default();
        for i in 0..MAX_ENTRIES + 10 {
            let keys: String = i.to_string().bytes().map(|b| (b - b'0' + b'a') as char).collect();
            assert!(m.learn(&keys, "字", &[keys.len() as u8]));
        }
        assert!(m.len() <= MAX_ENTRIES);
        assert!(!m.get("eabf").is_empty() || m.len() > MAX_ENTRIES / 2);
    }
}
