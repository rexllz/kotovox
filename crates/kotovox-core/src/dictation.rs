//! What speech recognition should know about the user and the text field, for one recording.

use crate::context::Preference;
use crate::latin::{self, LatinWords};
use crate::memory::{Memory, Misheard};
pub use crate::revision::WholeWord;
pub use crate::topic::Topic;

/// Text before the cursor. The language model does not look further back.
pub const BEFORE: usize = 128;
/// The helper retains word timings only for bounded submissions.
pub const MAX_TRACE_BYTES: usize = 8192;
/// A request with no field hints, personal vocabulary, learning or capture.
pub const TRANSIENT: &str = "transient";
// More words than these would only be mistaken for something else.
const NEARBY: usize = 8;
pub(crate) const LEARNED: usize = 64;
const MISHEARD: usize = 64;
const CHOSEN: usize = 32;

pub(crate) fn is_name(word: &str) -> bool {
    latin::acceptable(word) && word.len() >= 3
}

/// Text and words that are likely to come up. All of it stays on this computer, and nothing here
/// is written to a file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hints {
    /// What was written before, as context.
    pub before: String,
    /// Names in the same line.
    pub nearby: Vec<String>,
    /// Names that the user has written, recent and frequent ones first.
    pub learned: Vec<String>,
    /// Words that the user had to correct.
    pub misheard: Vec<Misheard>,
    /// Chinese words that the user had to choose while typing.
    pub chosen: Vec<String>,
    /// Terms repeated or explicitly corrected in this input context.
    pub topic: Vec<String>,
    /// Optional per-term strength in eighths. An older frontend sends none.
    pub strengths: Vec<u8>,
    /// One submitted correction, only for a matching whole utterance in this field.
    pub whole: Option<WholeWord>,
}

/// A correction to a particular committed microphone request. No surrounding text crosses here.
#[derive(Debug, PartialEq, Eq)]
pub struct Feedback {
    /// Nonzero, unique for the lifetime of the input method.
    pub turn: u64,
    /// The text the user replaced.
    pub heard: String,
    /// The spelling the user supplied.
    pub meant: String,
    /// Byte position within the original dictation, only for a repeated word
    /// resolved by a single edit. Never a position in the application.
    pub offset: Option<usize>,
}

impl Feedback {
    /// Keep a correction within one short line of the private helper protocol.
    pub fn message(&self) -> Option<String> {
        self.valid().then(|| {
            let suffix = self.offset.map_or_else(String::new, |at| format!("\tat={at}"));
            format!("correct\t{}\t{}\t{}{suffix}\n", self.turn, self.heard, self.meant)
        })
    }

    /// Read a correction after the line terminator has been removed.
    pub fn read(line: &str) -> Option<Self> {
        let mut fields = line.strip_prefix("correct\t")?.split('\t');
        let turn = fields.next()?.parse().ok()?;
        let (heard, meant) = (fields.next()?.into(), fields.next()?.into());
        let offset = match fields.next() {
            Some(field) => Some(field.strip_prefix("at=")?.parse().ok()?),
            None => None,
        };
        let f = Self { turn, heard, meant, offset };
        (fields.next().is_none() && f.valid()).then_some(f)
    }

    fn valid(&self) -> bool {
        self.turn != 0
            && self.offset.is_none_or(|at| at.saturating_add(self.heard.len()) <= MAX_TRACE_BYTES)
            && !self.heard.eq_ignore_ascii_case(&self.meant)
            && [&self.heard, &self.meant]
                .iter()
                .all(|word| (2..=64).contains(&word.len()) && !word.contains(char::is_control))
    }
}

impl Hints {
    /// Field-local hints, strongest first. Keep the old weight for an
    /// unscored list instead of attributing a score to the wrong term.
    pub fn topics(&self) -> impl Iterator<Item = (&str, f32)> + Clone {
        self.topic.iter().enumerate().map(|(i, s)| {
            let strength = self
                .strengths
                .get(i)
                .filter(|_| self.strengths.len() == self.topic.len())
                .copied()
                .unwrap_or(8)
                .clamp(1, crate::topic::MAX_STRENGTH);
            (s.as_str(), f32::from(strength) / 8.)
        })
    }

    /// Whether this field supports the whole spelling now. A name saved
    /// in another field does not, by itself, establish the current topic.
    pub fn is_active(&self, text: &str) -> bool {
        self.nearby.iter().any(|n| text.eq_ignore_ascii_case(n))
            || self.topics().any(|(term, strength)| strength >= 1. && text.eq_ignore_ascii_case(term))
    }

    /// What is known without a text field.
    pub fn from_memory(memory: &Memory) -> Self {
        Self {
            learned: memory.speech_names(),
            misheard: memory.misheard(MISHEARD),
            chosen: memory.chosen_words(CHOSEN),
            ..Self::default()
        }
    }

    /// Adds the names in a line, the last ones first. Whole addresses, paths and identifiers are
    /// left out instead of taken apart.
    pub(crate) fn add_nearby(&mut self, line: &str, latin: &LatinWords) {
        let separate = |c: char| !c.is_ascii() || c.is_ascii_whitespace() || ",;!?()[]{}\"'`".contains(c);
        for token in line.split(separate).rev() {
            let word = token.trim_end_matches(['.', ':']);
            let new = !self.nearby.iter().any(|n| n.eq_ignore_ascii_case(word));
            if self.nearby.len() < NEARBY && is_name(word) && new && latin.likely_name(word) {
                self.nearby.push(word.into());
            }
        }
    }

    /// The lines that start a recording. A speech process that is older than this program skips
    /// those it does not know.
    pub fn request(&self) -> String {
        let clean = |text: &str| text.replace(|c: char| c.is_control(), " ");
        let mut lines = format!("before\t{}\n", clean(&self.before));
        lines += &format!("hints\t{}\t{}\n", self.nearby.join(" "), self.learned.join(" "));
        if !self.topic.is_empty() {
            let items = self
                .topic
                .iter()
                .enumerate()
                .filter(|(_, v)| crate::topic::valid(v))
                .take(crate::topic::LIMIT);
            let words = items.clone().map(|(_, word)| word.as_str()).collect::<Vec<_>>();
            lines += &format!("topic\t{}\n", words.join("\t"));
            if !words.is_empty() && self.strengths.len() == self.topic.len() {
                let scores = items.map(|(i, _)| self.strengths[i].to_string()).collect::<Vec<_>>();
                lines += &format!("strengths\t{}\n", scores.join("\t"));
            }
        }
        if let Some(word) = &self.whole {
            lines += &format!("whole\t{}\t{}\n", word.heard, word.meant);
        }
        for word in &self.misheard {
            lines += &format!("misheard\t{}\t{}\n", clean(&word.meant), word.heard.join("\t"));
            for alias in &word.reinforced {
                if let Some(i) = word.heard.iter().position(|s| s == alias) {
                    // The old message was unambiguous only for a single
                    // reading. Older helpers ignore the indexed form.
                    if word.heard.len() == 1 {
                        lines += &format!("reinforced\t{}\n", clean(&word.meant));
                    } else {
                        lines += &format!("reinforced\t{}\t{i}\n", clean(&word.meant));
                    }
                }
            }
            for (heard, rank) in &word.ranks {
                if let Some(i) = word.heard.iter().position(|s| s == heard) {
                    lines += &format!("rank\t{i}\t{}\n", rank.encode());
                }
            }
        }
        lines += &format!("chosen\t{}\nstart\n", self.chosen.join(" "));
        lines
    }

    /// Reads one line of a request. Returns false if it is something else.
    pub fn read(&mut self, line: &str) -> bool {
        let Some((kind, rest)) = line.split_once('\t') else { return false };
        let words = |text: &str, max: usize, good: fn(&str) -> bool| {
            text.split(' ').filter(|w| good(w)).take(max).map(String::from).collect()
        };
        match kind {
            "before" => {
                let start = rest.char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
                self.before = rest[start..].into();
            }
            "hints" => {
                let (nearby, learned) = rest.split_once('\t').unwrap_or((rest, ""));
                self.nearby = words(nearby, NEARBY, is_name);
                self.learned = words(learned, LEARNED, is_name);
            }
            "whole" => {
                self.whole = rest.split_once('\t').and_then(|(a, b)| WholeWord::parse(a, b));
            }
            "misheard" if self.misheard.len() < MISHEARD => {
                let mut fields = rest.split('\t').filter(|f| !f.is_empty()).map(String::from);
                let Some(meant) = fields.next() else { return true };
                self.misheard.push(Misheard {
                    meant,
                    heard: fields.take(MISHEARD).collect(),
                    ..Default::default()
                });
            }
            "reinforced" => {
                let Some(word) = self.misheard.last_mut() else { return true };
                let alias = match rest.split_once('\t') {
                    Some((name, index)) if name == word.meant => {
                        index.parse::<usize>().ok().and_then(|i| word.heard.get(i))
                    }
                    None if rest == word.meant && word.heard.len() == 1 => word.heard.first(),
                    _ => None,
                };
                if let Some(alias) = alias
                    && !word.reinforced.contains(alias)
                {
                    word.reinforced.push(alias.clone());
                }
            }
            "rank" => {
                if let Some(word) = self.misheard.last_mut()
                    && let Some((index, encoded)) = rest.split_once('\t')
                    && let Some(heard) = index.parse::<usize>().ok().and_then(|i| word.heard.get(i))
                    && !word.ranks.iter().any(|(word, _)| word == heard)
                    && let Some(rank) = Preference::decode(encoded)
                {
                    word.ranks.push((heard.clone(), rank));
                }
            }
            "topic" => {
                self.strengths.clear();
                self.topic = rest
                    .split('\t')
                    .filter(|w| crate::topic::valid(w))
                    .take(crate::topic::LIMIT)
                    .map(String::from)
                    .collect()
            }
            "strengths" => {
                let scores: Option<Vec<u8>> = rest
                    .split('\t')
                    .take(crate::topic::LIMIT + 1)
                    .map(|s| s.parse().ok().filter(|n| (1..=crate::topic::MAX_STRENGTH).contains(n)))
                    .collect();
                self.strengths = scores.filter(|v| v.len() == self.topic.len()).unwrap_or_default();
            }
            "chosen" => self.chosen = words(rest, CHOSEN, |w| !w.is_empty() && !w.is_ascii()),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearby_terms_are_bounded_and_do_not_split_identifiers() {
        let words = LatinWords::parse("existing\nexample\nDocker\t1\n");
        let nearby = |line: &str| {
            let mut hints = Hints::default();
            hints.add_nearby(line, &words);
            hints.nearby
        };
        let line = "existing Example 现在使用RillForge，测试rillforge，再试RillForge。Docker dev@example.com \
                    token=PrivateValue /tmp/HiddenHome https://PrivateName.com MetaTag_42 x1z a-b";
        assert_eq!(nearby(line), ["Docker", "RillForge"]);
        let many = "First Second Third Fourth Fifth Sixth Seventh Eighth Ninth Tenth";
        assert_eq!((nearby(many).len(), nearby(many)[0].as_str()), (NEARBY, "Tenth"));
    }

    #[test]
    fn malformed_whole_words_clear_the_preference() {
        let mut h = Hints::default();
        for bad in [
            "",
            "工\t公",
            "版本\t版号\textra",
            "周一\t周二",
            "常用\t常用",
            "通勤\t使用",
            "甲乙\t丙丁",
            "String\tstring",
            "商用\t常用。",
            "市内\t市\n",
        ] {
            assert!(h.read("whole\t商用\t常用") && h.whole.is_some());
            assert!(h.read(&format!("whole\t{bad}")) && h.whole.is_none(), "{bad:?}");
        }
    }

    #[test]
    fn topic_strengths_must_describe_the_whole_current_list() {
        let mut h = Hints::default();
        assert!(h.read("topic\tLakeMist\tRiverSand"));
        for line in [
            "strengths\t12",
            "strengths\t1\t13",
            "strengths\t0\t7",
            "strengths\t1\twoops",
            "strengths\t11\t5\t2",
        ] {
            assert!(h.read(line));
            assert!(h.strengths.is_empty());
            assert_eq!(h.topics().collect::<Vec<_>>(), [("LakeMist", 1.), ("RiverSand", 1.)]);
        }
        assert!(h.read("strengths\t12\t2"));
        assert_eq!(h.topics().collect::<Vec<_>>(), [("LakeMist", 1.5), ("RiverSand", 0.25)]);
        assert!(h.read("topic\tSandLake\tMistRiver"));
        assert!(h.strengths.is_empty());
    }

    #[test]
    fn repeated_readings_keep_their_identity_across_helper_versions() {
        let mut h = Hints::default();
        for line in [
            "reinforced\tOther",
            "misheard\tMistKit\tmist",
            "reinforced\tMistKit",
            "misheard\tLakeBox\tlakes\tlinks\tlags",
            "reinforced\tLakeBox",
            "reinforced\tMistKit\t0",
            "reinforced\tLakeBox\t3",
            "reinforced\tLakeBox\t2\t0",
        ] {
            assert!(h.read(line));
        }
        assert_eq!(h.misheard[0].reinforced, ["mist"]);
        assert!(h.misheard[1].reinforced.is_empty());
        for i in [2, 0, 2] {
            assert!(h.read(&format!("reinforced\tLakeBox\t{i}")));
        }
        assert_eq!(h.misheard[1].reinforced, ["lags", "lakes"]);
        let data = h.request();
        assert!(data.contains("reinforced\tMistKit\n"));
        assert!(!data.contains("reinforced\tLakeBox\n"));
        let mut received = Hints::default();
        for line in data.lines() {
            received.read(line);
        }
        assert_eq!(received, h);
    }

    #[test]
    fn a_request_arrives_as_it_was_sent() {
        let word = Misheard {
            meant: "Claude Code".into(),
            heard: vec!["cloud code".into(), "克劳德".into()],
            ranks: vec![("cloud code".into(), Preference::default())],
            reinforced: vec!["克劳德".into()],
        };
        let hints = Hints {
            before: "打开项目，".into(),
            nearby: vec!["niri".into()],
            learned: vec!["Kotovox".into(), "Rust".into()],
            misheard: vec![
                word,
                Misheard { meant: "浏览器".into(), heard: vec!["游览器".into()], ..Default::default() },
            ],
            chosen: vec!["线程".into()],
            topic: vec!["delta forge".into(), "输入法".into()],
            strengths: vec![12, 5],
            whole: WholeWord::parse("进程", "进城"),
        };
        let read = |request: &str| {
            let mut hints = Hints::default();
            let rest: Vec<_> = request.lines().filter(|l| !hints.read(l)).map(String::from).collect();
            (hints, rest)
        };
        assert_eq!(read(&hints.request()), (hints, vec!["start".to_string()]));
        assert_eq!(read(&Hints::default().request()).0, Hints::default());
        // Text can never become a command.
        let odd = Hints { before: "a\nstop\tb".into(), ..Hints::default() };
        let (back, rest) = read(&odd.request());
        assert_eq!((back.before.as_str(), rest.len()), ("a stop b", 1));
        // The frontend can be older than the speech process.
        let (old, _) =
            read("misheard\tMistKit\tmist\nmisheard\tSkyLake\tsky lake\nreinforced\tMistKit\nstart\n");
        assert_eq!(old.misheard.len(), 2);
        assert!(old.misheard.iter().all(|w| w.reinforced.is_empty()));
        let (old, _) = read("hints\tFoo/Bar :100 Name\0Arg Alpha\tbad@term AxiOm\nstart\n");
        assert_eq!((old.nearby, old.learned), (vec!["Alpha".to_string()], vec!["AxiOm".to_string()]));
        let long = Hints { before: "字".repeat(500), ..Hints::default() };
        assert_eq!(read(&long.request()).0.before.chars().count(), BEFORE);
    }
}
