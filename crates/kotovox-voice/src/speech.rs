//! The models, and the names to expect in a recording.

use crate::system::System;
use crate::text;
use kotovox_core::config::{Config, Paths, Words};
use kotovox_core::dictation::{Hints, Topic};
use kotovox_core::latin::LatinWords;
use kotovox_core::lexicon::Lexicon;
use kotovox_core::lm::LanguageModel;
use kotovox_core::memory::Memory;
use kotovox_lm::Llama;
use kotovox_speech::names::{Name, OWN};
use kotovox_speech::recording::Recording;
use kotovox_speech::{Ears, Listener};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Extra weight for names in the current line, in natural logs.
const NEARBY: f32 = 1.0;
/// Words in the technical list are known well enough to be heard right.
const WELL_KNOWN: f32 = 9.0;

/// A stock benchmark uses only installed data and the supplied audio.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Local,
    Stock,
}

impl Profile {
    // Dictation can fall back to speech alone. A benchmark must not compare
    // a degraded recognizer to a complete installation without noticing.
    fn component<T>(
        self,
        name: &str,
        result: Result<T, impl std::fmt::Display>,
    ) -> Result<Option<T>, String> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(e) if self == Self::Stock => Err(format!("stock {name}: {e}")),
            Err(e) => {
                eprintln!("kotovox-voice: {e}");
                Ok(None)
            }
        }
    }
}

/// A short English phrase embedded in Chinese can be a term even when each word
/// alone is common. Treat it as one acoustic candidate for this recording only.
/// Keep identifiers intact and avoid taking word pairs out of longer English prose.
fn nearby_phrases(before: &str) -> impl Iterator<Item = &str> {
    before
        .rsplit(|c: char| !c.is_ascii() || ",;!?()[]{}<>".contains(c))
        .map(str::trim)
        .filter(|phrase| {
            let valid = |s: &str| (2..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic());
            phrase.len() <= 32 && phrase.split_once(' ').is_some_and(|(a, b)| valid(a) && valid(b))
        })
        .take(4)
}

/// Isolated topic memory for an ordered stock replay. It receives only
/// decoded output and an opaque field number, never a reference or tag.
#[derive(Default)]
pub(crate) struct TopicReplay {
    field: Option<usize>,
    topic: Topic,
    latin: Option<LatinWords>,
    pub active: usize,
}

impl TopicReplay {
    pub fn submitted(&mut self, output: &str) {
        if !output.trim().is_empty() {
            self.topic.observe(Instant::now(), output);
        }
    }

    pub fn begin(&mut self, speech: &mut Speech, field: usize) -> Result<Recording, String> {
        if speech.profile != Profile::Stock {
            return Err("topic replay requires the stock profile".into());
        }
        if self.field.replace(field) != Some(field) {
            self.topic = Topic::default();
            speech.known.clear();
        }
        let lexicon = speech.lexicon.as_deref().ok_or("missing stock dictionary")?;
        let latin = self.latin.get_or_insert_with(|| LatinWords::parse(lexicon.latin()));
        // A run of rows represents one uninterrupted conversation. Age
        // votes by turns only, independent of benchmark machine speed.
        let (topic, strengths) = self.topic.hints(Duration::MAX, lexicon, latin);
        if topic.is_empty() {
            return Ok(speech.begin(None));
        }
        self.active += 1;
        Ok(speech.with_hints(Hints { topic, strengths, ..Hints::default() }))
    }
}

/// The models and the names, kept between recordings.
pub struct Speech {
    ears: Box<dyn Ears>,
    profile: Profile,
    lexicon: Option<Arc<Lexicon>>,
    paths: Paths,
    personal: Words,
    technical: Vec<String>,
    system: System,
    /// How well known each name is. Finding out takes longer than hearing a sentence.
    known: HashMap<String, f32>,
}

impl Speech {
    /// Loads everything that is installed. Only the speech model is required.
    pub fn load(paths: Paths) -> Result<Self, String> {
        Self::load_profile(paths, Profile::Local)
    }

    /// Require the full typing and speech stack for comparable verbatim runs.
    pub fn stock(paths: Paths) -> Result<Self, String> {
        Self::load_profile(paths, Profile::Stock)
    }

    fn load_profile(paths: Paths, profile: Profile) -> Result<Self, String> {
        let threads = match profile {
            Profile::Local => Config::load(&paths).threads,
            Profile::Stock => Config::default().threads,
        };
        let lexicon = profile.component("dictionary", Lexicon::open(&paths.dictionary()))?.map(Arc::new);
        let reader = profile.component("typing model", Llama::load(&paths.typing_model(), threads))?;
        let reader = reader.map(|r| Box::new(r) as Box<dyn LanguageModel>);
        let ears = Listener::load(&paths.voice_model(), threads, reader, lexicon.clone());
        let mut ears = ears.map_err(|e| e.to_string())?;
        ears.set_verbatim(true);
        let mut speech = Self::with_profile(Box::new(ears), paths, threads, profile);
        // Speech needs only the weighted entries, not a second copy of the typing index.
        for line in lexicon.iter().flat_map(|l| l.latin().lines()) {
            if let Some((word, weight)) = line.split_once('\t')
                && weight != "0"
                && word.len() > 2
            {
                speech.technical.push(word.to_owned());
            }
        }
        speech.lexicon = lexicon;
        Ok(speech)
    }

    #[cfg(test)]
    pub fn new(ears: Box<dyn Ears>, paths: Paths, threads: usize) -> Self {
        Self::with_profile(ears, paths, threads, Profile::Local)
    }

    fn with_profile(ears: Box<dyn Ears>, paths: Paths, _threads: usize, profile: Profile) -> Self {
        let (personal, system) = (Words::default(), System::default());
        Self {
            ears,
            profile,
            lexicon: None,
            paths,
            personal,
            technical: Vec::new(),
            system,
            known: HashMap::new(),
        }
    }

    /// Starts a recording. File transcription and older frontends send no hints and use the saved
    /// choices. A new frontend sends the live ones, even when there are none, so forgetting a name
    /// takes effect immediately.
    pub fn begin(&mut self, hints: Option<Hints>) -> Recording {
        // Do not even discover desktop names or read personal state for a stock run.
        if self.profile == Profile::Stock {
            return self.begin_transient();
        }
        self.personal = Words::load(&self.paths.words());
        let hints = hints.unwrap_or_else(|| Hints::from_memory(&Memory::open(&self.paths.memory)));
        self.with_hints(hints)
    }

    /// Built-in words only. A previous turn may have loaded corrections
    /// that would otherwise still apply after decoding.
    pub fn begin_transient(&mut self) -> Recording {
        self.personal = Words::default();
        self.known.clear();
        let names = self.ears.prepare(self.technical_names().collect());
        Recording::new(String::new(), names)
    }

    // Replay tests supply only the context and vocabulary learned in
    // memory during this run. Never open the user's profile here.
    #[cfg(test)]
    pub(crate) fn replay_hints(&mut self, hints: Hints) -> Recording {
        assert!(self.profile == Profile::Stock);
        self.with_hints(hints)
    }

    fn with_hints(&mut self, mut hints: Hints) -> Recording {
        let names = self.names(&hints);
        // After Enter the field is often empty. One short, confirmed or
        // repeated term can prime the character model before it prunes a
        // plausible spelling. Never displace actual text or use a saved
        // correction from another field as the subject of this one.
        let mut before = std::mem::take(&mut hints.before);
        if before.is_empty()
            && let Some(lexicon) = &self.lexicon
            && let Some((topic, _)) = hints.topics().find(|(t, strength)| {
                *strength >= 1.
                    && lexicon
                        .short_names()
                        .iter()
                        .any(|(name, latin)| *t == name || t.eq_ignore_ascii_case(latin))
            })
        {
            before = format!("{topic}。");
        }
        let mut names = self.ears.prepare(names);
        names.expect_topics(&before, hints.topics());
        let mut recording = Recording::new(before, names);
        recording.whole = hints.whole.filter(|w| self.lexicon.as_deref().is_some_and(|l| w.likely(l)));
        recording
    }

    /// Share the public dictionary with the offline scorer. The microphone
    /// path never sees the scorer's references.
    pub(crate) fn dictionary(&self) -> Option<Arc<Lexicon>> {
        self.lexicon.clone()
    }

    /// The complete recording, including final vocabulary preferences.
    pub fn hear(&mut self, recording: &mut Recording, samples: &[f32]) -> Result<String, String> {
        let raw = self.recognize(recording, samples)?;
        Ok(self.render(recording, &raw, true))
    }

    /// Decoder output before personal substitutions.
    pub fn recognize(&mut self, recording: &mut Recording, samples: &[f32]) -> Result<String, String> {
        recording.text(samples, self.ears.as_mut()).map_err(|e| e.to_string())
    }

    /// A release can supersede an in-flight preview without consuming its audio.
    pub fn preview(
        &mut self,
        recording: &mut Recording,
        samples: &[f32],
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<String>, String> {
        recording.preview(samples, self.ears.as_mut(), stop).map_err(|e| e.to_string())
    }

    /// Explicit vocabulary takes precedence. A cached preview still needs
    /// the whole-word check on release, after all audio has arrived.
    pub fn render(&self, recording: &Recording, raw: &str, done: bool) -> String {
        let mut text = text::correct(raw, &self.personal.corrections);
        if done
            && text == raw
            && let Some(word) = &recording.whole
        {
            word.apply(&mut text);
        }
        text
    }

    /// The names to expect, the most certain ones first.
    fn names(&mut self, hints: &Hints) -> Vec<Name> {
        let name = |text: &str, weight: f32| Name { weight, ..Name::new(text) };
        let mut names: Vec<Name> = self.personal.words.iter().map(|w| name(w, OWN)).collect();
        for (heard, meant) in &self.personal.corrections {
            names.push(Name { heard: vec![heard.clone()], ..name(meant, OWN) });
        }
        names.extend(hints.misheard.iter().map(|word| {
            let mut name = Name::correction(word, hints);
            if name.needs_context && name.text.is_ascii() && name.text.contains(' ') {
                name.technical_phrase = name
                    .text
                    .split_ascii_whitespace()
                    .all(|part| self.technical.iter().any(|term| term.eq_ignore_ascii_case(part)));
            }
            name
        }));
        // Repeated terms can tip a close match but must never disable an
        // existing correction by reintroducing its alias as a preferred name.
        for (word, strength) in hints.topics() {
            if kotovox_core::measure::valid(word) {
                continue;
            }
            let conflicts = names.iter().any(|n| {
                n.text.eq_ignore_ascii_case(word) || n.heard.iter().any(|h| h.eq_ignore_ascii_case(word))
            });
            if !conflicts && !hints.learned.iter().chain(&hints.nearby).any(|s| s.eq_ignore_ascii_case(word))
            {
                names.push(name(word, NEARBY * strength));
            }
        }
        let certain = names.len();
        // A name typed elsewhere can supply capitalization. Do not promote
        // a similar sound until this field gives us a reason to expect it.
        names.extend(hints.learned.iter().map(|w| {
            let active = hints.is_active(w);
            Name { confirmed_only: !active, ..name(w, if active { OWN } else { 0. }) }
        }));
        names.extend(hints.nearby.iter().map(|w| name(w, NEARBY)));
        names.extend(hints.chosen.iter().map(|w| name(w, 0.0)));
        let mine = names.len();
        let phrases: Vec<_> = nearby_phrases(&hints.before)
            .filter(|p| {
                !self.personal.corrections.iter().any(|(old, _)| old.eq_ignore_ascii_case(p))
                    && !names.iter().any(|n| {
                        n.text.eq_ignore_ascii_case(p) || n.heard.iter().any(|h| h.eq_ignore_ascii_case(p))
                    })
            })
            .map(|p| Name { weight: NEARBY, ..Name::new(p) })
            .collect();
        if self.profile == Profile::Local {
            let dictionary = self.lexicon.as_ref().map_or("", |l| l.latin());
            names.extend(self.system.names(dictionary).iter().map(|w| name(w, 0.0)));
        }
        self.look_up(&mut names);
        // An ordinary word is heard well without help. That it was written with a capital once is
        // no reason to write it so everywhere.
        names[certain..].iter_mut().filter(|n| n.is_ordinary()).for_each(|n| n.weight = 0.0);
        let expected = (0..).zip(names).filter(|(i, n)| *i < mine || !n.is_ordinary()).map(|(_, n)| n);
        expected.chain(phrases).chain(self.technical_names()).collect()
    }

    fn technical_names(&self) -> impl Iterator<Item = Name> {
        self.technical.iter().map(|w| Name { known: WELL_KNOWN, ..Name::new(w) })
    }

    fn look_up(&mut self, names: &mut [Name]) {
        let mut new: Vec<String> = names.iter().map(|n| n.text.to_lowercase()).collect();
        new.retain(|n| n.is_ascii());
        new.sort_unstable();
        new.dedup();
        // A warm helper can outlive many fields. Only cache scores for
        // words still supplied by this request or the current desktop.
        self.known.retain(|n, _| new.binary_search(n).is_ok());
        new.retain(|n| !self.known.contains_key(n));
        let words: Vec<&str> = new.iter().map(String::as_str).collect();
        let known = self.ears.familiarity(&words);
        self.known.extend(new.into_iter().zip(known));
        for name in names {
            name.known = self.known.get(&name.text.to_lowercase()).copied().unwrap_or(0.0);
        }
    }

    /// Forgets what was said last. The names stay.
    pub fn forget(&mut self) {
        self.ears.forget();
    }
}

#[cfg(test)]
mod vocabulary;

#[cfg(test)]
mod tests {
    use super::*;
    use kotovox_speech::names::Names;
    use kotovox_speech::{Error, Heard};

    /// Writes down which names it was told about.
    struct Mock;
    impl Ears for Mock {
        fn hear(&mut self, _: &[f32], before: &str, names: &mut Names) -> Result<Heard, Error> {
            let list = names.list().iter().filter(|n| n.weight > 0.0);
            let names: Vec<String> = list.map(|n| format!("{}={}", n.text, n.weight)).collect();
            Ok(Heard { text: format!("{before}|{}", names.join(" ")), ..Heard::default() })
        }
        fn familiarity(&mut self, words: &[&str]) -> Vec<f32> {
            words.iter().map(|w| if *w == "code" { 9.0 } else { 0.0 }).collect()
        }
    }

    #[test]
    fn familiarity_only_keeps_current_names_across_turns() {
        let nowhere = std::path::PathBuf::from("/dev/null");
        let paths = Paths { data: nowhere.clone(), config: nowhere.clone(), memory: nowhere };
        let mut speech = Speech::new(Box::new(Mock), paths, 1);
        for i in 0..128 {
            let name = format!("OnlyThisTurn{i}");
            let mut current = [Name::new("Code"), Name::new("CODE"), Name::new(&name)];
            speech.look_up(&mut current);
            assert_eq!(current[0].known, 9.);
            assert_eq!(current[1].known, 9.);
            assert!(speech.known.contains_key(&name.to_ascii_lowercase()));
            assert_eq!(speech.known.len(), 2);
        }
        speech.look_up(&mut []);
        assert!(speech.known.is_empty());
    }

    #[test]
    fn a_saved_spelling_does_not_claim_nearby_sounds_in_an_unrelated_field() {
        let nowhere = std::path::PathBuf::from("/dev/null");
        let paths = Paths { data: nowhere.clone(), config: nowhere.clone(), memory: nowhere };
        let mut speech = Speech::new(Box::new(Mock), paths, 1);
        speech.profile = Profile::Stock;
        let mut hints = Hints { learned: vec!["RiverNest".into()], ..Hints::default() };
        let mut lookup = |hints: &Hints| {
            let names = speech.names(hints);
            let n = names.iter().find(|n| n.text == "RiverNest").unwrap();
            (n.weight, n.confirmed_only)
        };
        assert_eq!(lookup(&hints), (0., true));
        hints.topic.push("RiverNestKit".into());
        assert_eq!(lookup(&hints), (0., true));
        hints.topic[0] = "rivernest".into();
        assert_eq!(lookup(&hints), (OWN, false));
        hints.strengths.push(7);
        assert_eq!(lookup(&hints), (0., true));
        hints.nearby.push("RiverNest".into());
        assert_eq!(lookup(&hints), (OWN, false));
        hints.nearby.clear();
        assert_eq!(lookup(&hints), (0., true));
    }

    #[test]
    fn short_corrections_keep_their_readings_and_need_field_evidence_for_a_boost() {
        let nowhere = std::path::PathBuf::from("/dev/null");
        let paths = Paths { data: nowhere.clone(), config: nowhere.clone(), memory: nowhere };
        let mut speech = Speech::new(Box::new(Mock), paths, 1);
        speech.profile = Profile::Stock;
        let mut memory = Memory::default();
        assert!(memory.mishear("veks", "Vex", true));
        let mut hints = Hints::from_memory(&memory);
        let mut lookup = |hints: &Hints| {
            let names = speech.names(hints);
            let name = names.iter().find(|n| n.text == "Vex").unwrap();
            assert_eq!(name.heard, ["veks"]);
            name.weight
        };
        assert_eq!(lookup(&hints), 0.);
        hints.topic.push("Vexel".into());
        assert_eq!(lookup(&hints), 0.);
        hints.topic[0] = "VEX".into();
        assert_eq!(lookup(&hints), OWN);
        hints.strengths.push(7);
        assert_eq!(lookup(&hints), 0.);
        hints.nearby.push("vex".into());
        assert_eq!(lookup(&hints), OWN);
        let score = |text: &str| {
            let word = kotovox_core::memory::Misheard { meant: text.into(), ..Default::default() };
            Name::correction(&word, &hints).weight
        };
        assert_eq!(score("Flag"), OWN);
        assert_eq!(score("VX"), 0.);
        assert_eq!(score("机房"), 1.);
    }

    #[test]
    fn automatic_corrections_in_a_new_field_restrict_homophones_in_both_scripts() {
        let nowhere = std::path::PathBuf::from("/dev/null");
        let paths = Paths { data: nowhere.clone(), config: nowhere.clone(), memory: nowhere };
        let mut speech = Speech::new(Box::new(Mock), paths, 1);
        speech.profile = Profile::Stock;
        let mut memory = Memory::default();
        assert!(memory.mishear("现成", "线程", true));
        assert!(memory.mishear("clear tree", "KlearTree", true));
        let mut hints = Hints::from_memory(&memory);
        let names = speech.names(&hints);
        assert!(names.iter().find(|n| n.text == "KlearTree").unwrap().confirmed_only);
        hints.nearby.push("kleartree".into());
        assert!(!speech.names(&hints).iter().find(|n| n.text == "KlearTree").unwrap().confirmed_only);
        let mut restricted =
            |hints: &Hints| speech.names(hints).iter().find(|n| n.text == "线程").unwrap().confirmed_only;
        assert!(restricted(&hints));
        hints.topic.push("线程池".into());
        assert!(restricted(&hints));
        hints.topic[0] = "线程".into();
        assert!(!restricted(&hints));
        hints.strengths.push(7);
        assert!(restricted(&hints));
        hints.nearby.push("线程".into());
        assert!(!restricted(&hints));
        speech.personal.corrections.push(("现成".into(), "线程".into()));
        let explicit = speech.names(&Hints::default());
        assert!(!explicit.iter().find(|n| n.text == "线程").unwrap().confirmed_only);
    }

    #[test]
    fn technical_phrases_require_all_words_in_the_dictionary() {
        let nowhere = std::path::PathBuf::from("/dev/null");
        let paths = Paths { data: nowhere.clone(), config: nowhere.clone(), memory: nowhere };
        let mut speech = Speech::new(Box::new(Mock), paths, 1);
        speech.profile = Profile::Stock;
        let edit = kotovox_core::memory::Misheard {
            meant: "River Trail".into(),
            heard: vec!["river tail".into()],
            ..Default::default()
        };
        let hints = Hints { misheard: vec![edit], ..Hints::default() };
        let recognized = |speech: &mut Speech| {
            speech.names(&hints).iter().find(|n| n.text == "River Trail").unwrap().technical_phrase
        };
        speech.technical.push("river".into());
        assert!(!recognized(&mut speech));
        speech.technical.push("TRAIL".into());
        assert!(recognized(&mut speech));
    }

    #[test]
    fn nearby_terms_keep_word_boundaries() {
        let got: Vec<_> =
            nearby_phrases("使用 river loom 和 Pixel Bench，请看 a longer phrase，foo/bar baz，abc_foo bar")
                .collect();
        assert_eq!(got, ["Pixel Bench", "river loom"]);
    }

    #[test]
    fn stock_uses_only_fixed_technical_names_without_repairs_or_user_state() {
        struct Probe;
        impl Ears for Probe {
            fn hear(&mut self, _: &[f32], before: &str, names: &mut Names) -> Result<Heard, Error> {
                assert!(before.is_empty());
                assert_eq!(names.list().len(), 1);
                assert_eq!(names.list()[0].text, "MapBridge");
                Ok(Heard { text: "sky dock".into(), ..Heard::default() })
            }
            fn familiarity(&mut self, _: &[&str]) -> Vec<f32> {
                panic!("stock runs must skip the local name lookup");
            }
        }
        let home = crate::support::Home::new();
        let dir = home.0.clone();
        let paths = Paths { data: dir.clone(), config: dir.clone(), memory: dir.join("memory.tsv") };
        std::fs::write(paths.words(), "sky dock => SkyDock\n").unwrap();
        let mut memory = Memory::open(&paths.memory);
        memory.learn("rivernest", "RiverNest", &[9]);
        memory.save().unwrap();
        assert!(matches!(Speech::stock(paths.clone()), Err(e) if e.starts_with("stock dictionary:")));
        let mut local = Speech::new(Box::new(Probe), paths.clone(), 1);
        local.personal = Words::load(&paths.words());
        let input = Recording::new(String::new(), local.ears.prepare(vec![]));
        assert_eq!(local.render(&input, "sky dock", true), "SkyDock");
        local.technical.push("MapBridge".into());
        local.known.insert("retired".into(), 1.);
        let mut recording = local.begin_transient();
        assert!(local.known.is_empty());
        assert_eq!(local.hear(&mut recording, &[0.1, -0.1].repeat(2000)).unwrap(), "sky dock");
        let mut speech = Speech::with_profile(Box::new(Probe), paths, 1, Profile::Stock);
        speech.technical.push("MapBridge".into());
        let hints =
            Hints { before: "GardenDeck".into(), nearby: vec!["SunsetMap".into()], ..Hints::default() };
        for h in [None, Some(hints)] {
            let mut recording = speech.begin(h);
            assert_eq!(speech.hear(&mut recording, &[0.1, -0.1].repeat(2000)).unwrap(), "sky dock");
        }
    }

    #[test]
    fn a_whole_word_is_never_a_beam_hint_or_a_prefix_rewrite() {
        let home = crate::support::Home::new();
        let dir = home.0.clone();
        let paths = Paths { data: dir.clone(), config: dir.clone(), memory: dir.join("memory.tsv") };
        let mut b = kotovox_core::lexicon::Builder::default();
        for (word, reading, count) in [
            ("商", "shang", 9_000_000),
            ("常", "chang", 9_000_000),
            ("用", "yong", 10),
            ("商用", "shang yong", 50),
            ("常用", "chang yong", 900_000),
        ] {
            b.add(word, reading, count);
        }
        b.write(&paths.dictionary()).unwrap();
        let mut speech = Speech::with_profile(Box::new(Mock), paths.clone(), 1, Profile::Stock);
        let mut h = Hints::default();
        assert!(h.read("whole\t商用\t常用"));
        assert!(speech.replay_hints(h.clone()).whole.is_none());
        speech.lexicon = Some(Arc::new(Lexicon::open(&paths.dictionary()).unwrap()));
        let r = speech.replay_hints(h.clone());
        for text in ["商用。", "商用", "商用?", "商用！"] {
            assert_eq!(speech.render(&r, text, false), text);
            assert_eq!(speech.render(&r, text, true), text.replace("商", "常"));
        }
        for text in
            ["只供商用", "商用，继续。", "商用。商用。", "商用.ai", "商用A", "商 用", "商用：", "商用\n"]
        {
            assert_eq!(speech.render(&r, text, true), text);
        }
        assert!(h.read("whole\t常用\t商用"));
        assert!(speech.replay_hints(h).whole.is_none());
        speech.personal.corrections.push(("商用".into(), "专业版".into()));
        assert_eq!(speech.render(&r, "商用。", true), "专业版。");
        let transient = speech.begin_transient();
        assert_eq!(speech.render(&transient, "商用。", true), "商用。");
    }

    #[test]
    fn replay_uses_only_prior_submissions_and_drops_them_at_a_boundary() {
        let home = crate::support::Home::new();
        let dir = home.0.clone();
        let paths = Paths { data: dir.clone(), config: dir.clone(), memory: dir.join("memory.tsv") };
        let mut builder = kotovox_core::lexicon::Builder::default();
        builder.add("中", "zhong", 1);
        builder.write(&paths.dictionary()).unwrap();
        std::fs::write(paths.words(), "SkyDock\n").unwrap();
        let mut local = Speech::new(Box::new(Mock), paths.clone(), 1);
        let mut replay = TopicReplay::default();
        assert!(replay.begin(&mut local, 1).is_err());
        let mut speech = Speech::with_profile(Box::new(Mock), paths.clone(), 1, Profile::Stock);
        speech.lexicon = Some(Arc::new(Lexicon::open(&paths.dictionary()).unwrap()));
        let mut hear = |replay: &mut TopicReplay, field| {
            let mut r = replay.begin(&mut speech, field).unwrap();
            let output = speech.hear(&mut r, &[0.1, -0.1].repeat(2000)).unwrap();
            speech.forget();
            output
        };
        assert_eq!(hear(&mut replay, 1), "|");
        replay.submitted("用 QX，QX。");
        assert_eq!(hear(&mut replay, 1), "|");
        replay.submitted("再试 QX。");
        assert_eq!(hear(&mut replay, 1), "|QX=1");
        assert_eq!(hear(&mut replay, 2), "|");
        assert_eq!(hear(&mut replay, 1), "|");
        assert_eq!(replay.active, 1);
        assert!(!paths.memory.exists());
    }

    #[test]
    fn live_hints_beat_saved_names_even_when_empty() {
        let home = crate::support::Home::new();
        let dir = home.0.clone();
        let paths = Paths { data: dir.clone(), config: dir.clone(), memory: dir.join("memory.tsv") };
        std::fs::create_dir(paths.voice_model()).unwrap();
        std::fs::write(paths.voice_model().join("verbatim"), "verbatim").unwrap();
        std::fs::write(paths.words(), "sky dock => SkyDock\n").unwrap();
        let mut memory = Memory::open(&paths.memory);
        memory.learn("rivernest", "RiverNest", &[9]);
        memory.learn("code", "Code", &[4]);
        assert!(memory.mishear("cloud fish", "CloudFish", true));
        memory.save().unwrap();
        let mut speech = Speech::new(Box::new(Mock), paths, 1);
        let mut hear = |hints| {
            let mut recording = speech.begin(hints);
            speech.hear(&mut recording, &[0.1, -0.1].repeat(2000)).unwrap()
        };
        // The saved correction arrives with its readings. Neither a typed
        // name nor an ordinary word gets a boost without a current topic.
        assert_eq!(hear(None), "|SkyDock=3 CloudFish=3");
        assert_eq!(hear(Some(Hints::default())), "|SkyDock=3");
        let repeated = Hints {
            topic: vec!["sky dock".into(), "lake street".into(), "输入法".into()],
            ..Hints::default()
        };
        assert_eq!(hear(Some(repeated)), "|SkyDock=3 lake street=1 输入法=1");
        assert_eq!(hear(Some(Hints::default())), "|SkyDock=3");
        let before = "打开sky dock".into();
        let live = Hints { before, nearby: vec!["TideBridge".into()], ..Hints::default() };
        assert_eq!(hear(Some(live)), "打开SkyDock|SkyDock=3 TideBridge=1");
    }
}
