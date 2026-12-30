//! Offline, one speaker per run. Labels filter the measurements, never the decode.
use super::{Paths, Speech, speaker};
use kotovox_core::lexicon::Lexicon;
use kotovox_core::sound::{Readings, distance};
use kotovox_speech::pronunciation::{Matches, Template, Trace};
use std::collections::{BTreeMap, BTreeSet};

fn words(text: &str) -> BTreeSet<String> {
    let mut words = BTreeSet::new();
    for run in text.split(|c: char| !c.is_ascii_alphabetic()) {
        if (3..=24).contains(&run.len()) {
            words.insert(run.to_ascii_lowercase());
        }
    }
    for run in text.split(|c: char| !('\u{3400}'..='\u{9fff}').contains(&c)) {
        let chars: Vec<_> = run.chars().collect();
        for n in [2, 3] {
            for part in chars.windows(n) {
                words.insert(part.iter().collect());
            }
        }
    }
    words
}

#[derive(Default)]
struct Counts {
    trials: usize,
    fixed: usize,
    adaptive: usize,
}

impl Counts {
    fn add(&mut self, hit: Matches) {
        self.trials += 1;
        self.fixed += usize::from(hit.fixed);
        self.adaptive += usize::from(hit.adaptive);
    }

    fn report(&self, label: &str) {
        println!("{label} trials={} fixed={} adaptive={}", self.trials, self.fixed, self.adaptive);
    }
}

#[derive(Default)]
struct Results {
    same: Counts,
    latin: Counts,
    tempo: Counts,
    different: Counts,
    near: Counts,
    shared: Counts,
    other_latin: Counts,
}

struct Saved {
    template: Template,
    reading: Vec<u8>,
    updated: usize,
}

#[derive(Default)]
struct Trial {
    saved: BTreeMap<String, Saved>,
    results: Results,
}

// Score against earlier observations only. Include both nearby pronunciations
// and distant controls. Break ties by spelling so the comparison is repeatable.
impl Trial {
    fn offer(&mut self, clip: usize, trace: &Trace, word: String, reading: Vec<u8>) {
        let example = trace.example(&word).expect("previously checked alignment");
        let Some(prior) = self.saved.get(&word) else {
            self.saved.insert(word, Saved { template: example, reading, updated: clip });
            return;
        };
        let hit = trace.compare(&word, &prior.template);
        let results = &mut self.results;
        results.same.add(hit);
        if word.is_ascii() {
            results.latin.add(hit);
        }
        let a = prior.template.parts().0;
        let b = example.parts().0;
        if a.max(b) * 4 >= a.min(b) * 5 {
            results.tempo.add(hit);
        }
        let mut controls: Vec<_> = self
            .saved
            .iter()
            .filter(|(name, other)| {
                other.updated < clip
                    && other.reading != reading
                    && !word.contains(name.as_str())
                    && !name.contains(&word)
            })
            .map(|(name, other)| {
                (distance(&reading, &other.reading, 0.8).unwrap_or(1.), name, &other.template)
            })
            .collect();
        controls.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        for &(d, name, template) in controls.iter().take(8).chain(controls.iter().skip(8).rev().take(4)) {
            let hit = trace.compare(&word, template);
            results.different.add(hit);
            if d < 0.4 {
                results.near.add(hit);
            }
            if word.is_ascii() || name.is_ascii() {
                results.other_latin.add(hit);
            } else if word.chars().any(|c| name.contains(c)) {
                results.shared.add(hit);
            }
        }
        let prior = self.saved.get_mut(&word).unwrap();
        if prior.template.observe(&example) {
            prior.updated = clip;
        }
    }
}

#[test]
#[ignore = "requires KOTOVOX_DATA and KOTOVOX_SPEAKER_TSV with one speaker's WAV files and references"]
fn compare_pronunciations() -> Result<(), String> {
    let paths = Paths::from_env();
    let dictionary = Lexicon::open(&paths.dictionary()).map_err(|_| "missing dictionary")?;
    let readings = Readings::new(&dictionary);
    drop(dictionary);
    let mut speech = Speech::stock(paths)?;
    let mut clips = Vec::new();
    let mut repetitions = BTreeMap::<String, usize>::new();
    let total = speaker::visit(|clip| {
        let mut recording = speech.begin(None);
        recording.personalize(|_, _| None);
        let raw = speech.recognize(&mut recording, clip.audio)?;
        speech.forget();
        let Some(trace) = recording.take_trace(&raw) else { return Ok(()) };
        let reference = words(clip.reference);
        let mut spans = Vec::new();
        for word in words(&raw) {
            if reference.contains(&word) && trace.example(&word).is_some() {
                let reading = readings.sounds(&word);
                if !reading.is_empty() {
                    *repetitions.entry(word.clone()).or_default() += 1;
                    spans.push((word, reading));
                }
            }
        }
        clips.push((trace, spans));
        Ok(())
    })?;
    println!("clips={total} usable={}", clips.len());
    let mut trial = Trial::default();
    for (clip, (trace, spans)) in clips.into_iter().enumerate() {
        for (word, reading) in spans {
            if repetitions[&word] >= 2 {
                trial.offer(clip, &trace, word, reading);
            }
        }
    }
    let r = trial.results;
    if r.same.trials == 0 {
        return Err("no recurring aligned words".into());
    }
    r.same.report("same");
    r.latin.report("same_latin");
    r.tempo.report("same_tempo_change");
    r.different.report("different");
    r.near.report("different_near");
    r.shared.report("different_shared_han");
    r.other_latin.report("different_including_latin");
    Ok(())
}

#[test]
fn only_complete_latin_words_and_adjacent_han_spans() {
    let spans = words("AB Rain RAIN。山河水，云天");
    assert_eq!(spans, BTreeSet::from(["rain", "山河", "河水", "山河水", "云天"].map(String::from)));
}
