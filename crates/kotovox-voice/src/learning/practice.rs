//! Simulate correcting each training utterance, then freeze memory.
//! No disk profile, microphone, application hints or cross-utterance prefix.
use super::{Profiles, key};
use crate::bench::{
    compare::{errors, normalize},
    has_name, speaker,
};
use crate::speech::Speech;
use kotovox_core::{
    Converter,
    config::Paths,
    dictation::{Feedback, Hints},
    lexicon::Lexicon,
    memory::Memory,
    scheme::{Rules, Scheme},
    session::{Key, Session, Surrounding},
};
use kotovox_lm::Llama;
use kotovox_speech::pronunciation::Trace;
use std::collections::HashSet;

#[derive(Default)]
struct Enrollment {
    profiles: Profiles,
    clips: usize,
    feedback: usize,
    accepted: usize,
}

impl Enrollment {
    fn teach(&mut self, converter: &mut Converter, stock: &str, label: &str, trace: Option<Trace>) {
        self.clips += 1;
        let mut field = Session::default();
        let turn = self.clips as u64;
        field.note_voice_turn(stock, turn);
        field.key(Key::Enter, Surrounding::Known(label), converter);
        let mut applied = HashSet::new();
        for edit in field.take_feedback().into_iter().take(8) {
            let Some(message) = edit.message() else { continue };
            let Some(edit) = Feedback::read(message.trim_end()) else { continue };
            assert_eq!(turn, edit.turn);
            self.feedback += 1;
            let Some(example) = trace.as_ref().and_then(|t| t.example_at(&edit.heard, edit.offset)) else {
                continue;
            };
            let k = key(&edit.heard, &edit.meant);
            if applied.insert(k) && self.profiles.observe(k, example) {
                self.accepted += 1;
            }
        }
    }
}

#[derive(Default)]
struct Replay {
    words: String,
    full: Option<String>,
    active: Vec<(String, String)>,
    trace: Option<Trace>,
}

// The same frozen spelling hints must reach both arms. If no saved
// template is eligible, the third decode would be identical to the second.
fn personalized(
    speech: &mut Speech,
    hints: &Hints,
    profiles: &Profiles,
    audio: &[f32],
) -> Result<Replay, String> {
    let mut result = Replay::default();
    let mut recording = speech.replay_hints(hints.clone());
    recording.personalize(|a, b| {
        let saved = profiles.find(a, b)?;
        result.active.push((a.to_ascii_lowercase(), b.to_ascii_lowercase()));
        Some(saved)
    });
    let full = speech.recognize(&mut recording, audio)?;
    speech.forget();
    if result.active.is_empty() {
        result.words = full;
        return Ok(result);
    }
    result.full = Some(full);
    let mut words = speech.replay_hints(hints.clone());
    // Keep times for the answer before acoustic tie-breaking. No saved
    // pronunciation can influence this decode.
    words.personalize(|_, _| None);
    result.words = speech.recognize(&mut words, audio)?;
    result.trace = words.take_trace(&result.words);
    speech.forget();
    Ok(result)
}

// A loaded template may never come up again. Count distinct recordings at
// each step, even when several earlier edits refer to the same name.
#[derive(Default, Debug, PartialEq, Eq)]
struct Recurrence {
    repeated: usize,
    missed: usize,
    alias: usize,
    matched: usize,
    controls: usize,
    control_matches: usize,
}

impl Recurrence {
    fn add(&mut self, reference: &str, replay: &Replay, profiles: &Profiles) {
        let reference = reference.to_ascii_lowercase();
        let words = replay.words.to_ascii_lowercase();
        let mut clip = Self::default();
        for (heard, meant) in &replay.active {
            let repeated = has_name(&reference, meant);
            if repeated {
                clip.repeated = 1;
                if has_name(&words, meant) {
                    continue;
                }
                clip.missed = 1;
            }
            if !has_name(&words, heard) {
                continue;
            }
            let matched = replay.trace.as_ref().is_some_and(|trace| {
                let saved = profiles.find(heard, meant).expect("only activated pairs are counted");
                trace.compare(heard, &saved).adaptive
            });
            if repeated {
                clip.alias = 1;
                clip.matched |= usize::from(matched);
            } else {
                clip.controls = 1;
                clip.control_matches |= usize::from(matched);
            }
        }
        self.repeated += clip.repeated;
        self.missed += clip.missed;
        self.alias += clip.alias;
        self.matched += clip.matched;
        self.controls += clip.controls;
        self.control_matches += clip.control_matches;
    }

    fn report(&self) {
        println!(
            "repeated={} missed={} alias={} matched={} controls={} control_matches={}",
            self.repeated, self.missed, self.alias, self.matched, self.controls, self.control_matches
        );
    }
}

#[derive(Default)]
struct Scores {
    clips: usize,
    characters: usize,
    eligible: usize,
    edits: [usize; 3],
    deletions: [usize; 3],
    changed: [usize; 2],
    improved: [usize; 2],
    worse: [usize; 2],
}

impl Scores {
    fn add(&mut self, reference: &[char], stock: &str, spelling: &str, full: Option<&str>) {
        self.clips += 1;
        self.characters += reference.len();
        self.eligible += usize::from(full.is_some());
        let results = [stock, spelling, full.unwrap_or(spelling)];
        let mut previous = 0;
        for (i, text) in results.iter().enumerate() {
            let e = errors(reference, &normalize(text));
            self.edits[i] += e.total();
            self.deletions[i] += e.deletions;
            if i > 0 {
                self.changed[i - 1] += usize::from(*text != results[i - 1]);
                self.improved[i - 1] += usize::from(e.total() < previous);
                self.worse[i - 1] += usize::from(e.total() > previous);
            }
            previous = e.total();
        }
    }

    fn report(&self) {
        println!("clips={} chars={} eligible={}", self.clips, self.characters, self.eligible);
        for (i, label) in ["stock", "spelling", "pronunciation"].iter().enumerate() {
            println!("{label} errors={} deletions={}", self.edits[i], self.deletions[i]);
            if i > 0 {
                println!(
                    "{label} changed={} better={} worse={}",
                    self.changed[i - 1],
                    self.improved[i - 1],
                    self.worse[i - 1]
                );
            }
        }
    }
}

#[test]
#[ignore = "requires KOTOVOX_DATA and KOTOVOX_SPEAKER_TSV with one speaker's WAV files and references"]
fn evaluate_corrections() -> Result<(), String> {
    let paths = Paths::from_env();
    let dictionary = Lexicon::open(&paths.dictionary()).map_err(|_| "missing dictionary")?;
    let scheme = Scheme::pinyin(dictionary.syllables(), Rules::default());
    let typing = Llama::load(&paths.typing_model(), kotovox_core::config::Config::default().threads)
        .map_err(|_| "missing typing model")?;
    let mut converter = Converter::new(dictionary, scheme, Memory::default(), Box::new(typing));
    let mut speech = Speech::stock(paths)?;
    let mut training = Enrollment::default();
    let mut prompts = HashSet::new();
    let mut scores = Scores::default();
    let mut recurrence = Recurrence::default();
    let mut frozen = Hints::default();
    speaker::visit(|clip| {
        let boundary = clip.total / 2;
        if clip.index == boundary {
            let source = Hints::from_memory(&converter.memory);
            for line in source.request().lines() {
                frozen.read(line);
            }
            if frozen != source {
                return Err("spelling hints did not survive the helper protocol".into());
            }
        }
        let reference = normalize(clip.reference);
        if !prompts.insert(reference.clone()) {
            return Ok(());
        }
        let mut recording = speech.begin(None);
        recording.personalize(|_, _| None);
        let stock = speech.recognize(&mut recording, clip.audio)?;
        speech.forget();
        if clip.index < boundary {
            training.teach(&mut converter, &stock, clip.reference, recording.take_trace(&stock));
        } else {
            let replay = personalized(&mut speech, &frozen, &training.profiles, clip.audio)?;
            scores.add(&reference, &stock, &replay.words, replay.full.as_deref());
            recurrence.add(clip.reference, &replay, &training.profiles);
        }
        Ok(())
    })?;
    if training.clips == 0 || scores.clips == 0 {
        return Err("need distinct prompts in each half".into());
    }
    println!(
        "enroll={} feedback={} accepted={} templates={} aliases={} names={}",
        training.clips,
        training.feedback,
        training.accepted,
        training.profiles.0.len(),
        frozen.misheard.len(),
        frozen.learned.len()
    );
    scores.report();
    recurrence.report();
    Ok(())
}

#[test]
fn measure_each_step_against_its_predecessor() {
    let mut results = Scores::default();
    results.add(&normalize("RiverLeaf"), "river reef", "river leaf", Some("RiverLeaf"));
    results.add(&normalize("山水"), "山水", "山", None);
    assert_eq!(results.edits, [2, 1, 1]);
    assert_eq!(results.changed, [2, 1]);
    assert_eq!(results.improved, [1, 0]);
    assert_eq!(results.worse, [1, 0]);
    assert_eq!(results.eligible, 1);
}

#[test]
fn count_recurring_terms_and_their_aliases_once_per_clip() {
    let mut result = Recurrence::default();
    let profiles = Profiles::default();
    let mut replay = Replay {
        active: vec![
            ("river leaf".into(), "riverleaf".into()),
            ("leaf".into(), "riverleaf".into()),
            ("sand".into(), "sandbank".into()),
        ],
        ..Default::default()
    };
    replay.words = "River Leaf 和 Sand".into();
    result.add("我说的是RiverLeaf 和 Sand", &replay, &profiles);
    assert_eq!(result, Recurrence { repeated: 1, missed: 1, alias: 1, controls: 1, ..Default::default() });
    replay.words = "Riverleaf, river leaf, sandy".into();
    result.add("RiverLeaf", &replay, &profiles);
    replay.words = "river leaflet".into();
    result.add("RiverLeaf", &replay, &profiles);
    result.add("RiverLeafy", &replay, &profiles);
    assert_eq!(result, Recurrence { repeated: 3, missed: 2, alias: 1, controls: 1, ..Default::default() });
}
