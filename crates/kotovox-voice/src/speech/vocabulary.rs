//! Time name lookup separately from whole-file recognition. Never read
//! the user's settings or print a recording, transcript or filename.
use super::{Hints, Name, Paths, Speech};
use crate::bench::{compare, speaker};
use kotovox_core::sound::Readings;
use kotovox_speech::{features::RATE, names::Names};
use std::hint::black_box;
use std::time::{Duration, Instant};

fn terms() -> Vec<&'static str> {
    // Use a fixed, public part of the vocabulary in place of private names.
    include_str!("../../../../data/tech.txt")
        .lines()
        .filter(|s| (4..=21).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic()))
        .take(180)
        .collect()
}

#[test]
#[ignore = "times repeated queries against growing word lists"]
fn lookup_cost() {
    time_lookups(false);
}

#[test]
#[ignore = "times names typed outside the current field"]
fn saved_spelling_lookup_cost() {
    time_lookups(true);
}

fn time_lookups(spelling_only: bool) {
    let words = terms();
    let readings = Readings::default();
    let mut inputs = Vec::new();
    for (i, &word) in words.iter().enumerate() {
        for s in [
            word.to_owned(),
            format!("{word}i"),
            format!("{word} {}", words[(i + 5) % words.len()]),
            format!("{} {word}", words[(i + 77) % words.len()]),
            word[..word.len() - 1].to_owned(),
        ] {
            inputs.push((readings.sounds(&s), s));
        }
    }
    for count in [0, 8, 32, 64, 128] {
        let data: Vec<_> = words[..count]
            .iter()
            .map(|w| Name {
                weight: if spelling_only { 0. } else { super::OWN },
                confirmed_only: spelling_only,
                ..Name::new(w)
            })
            .collect();
        let mut matches = 0;
        let started = Instant::now();
        for _ in 0..12 {
            let mut names = Names::new(data.clone(), &readings);
            for (sounds, text) in &inputs {
                matches += black_box(names.closest(black_box(sounds), black_box(text))).len();
            }
        }
        let micros = started.elapsed().as_micros();
        println!("names={count} queries={} matches={matches} us={micros}", 12 * inputs.len());
    }
}

#[test]
#[ignore = "requires KOTOVOX_DATA and KOTOVOX_SPEAKER_TSV with one speaker's WAV files and references"]
fn recognition_cost() -> Result<(), String> {
    let mut clips = Vec::new();
    speaker::visit(|clip| {
        if clips.len() < 20 && (2 * RATE..=10 * RATE).contains(&clip.audio.len()) {
            clips.push((clip.audio.to_owned(), compare::normalize(clip.reference)));
        }
        Ok(())
    })?;
    let Some((warmup, _)) = clips.first() else { return Err("no 2–10 second recordings".into()) };
    let samples: usize = clips.iter().map(|(pcm, _)| pcm.len()).sum();
    let characters: usize = clips.iter().map(|(_, label)| label.len()).sum();
    let words = terms();
    let mut speech = Speech::stock(Paths::from_env())?;
    let mut base = Vec::new();
    for count in [0, 8, 64, 128] {
        speech.personal.words = words[..count].iter().map(|s| s.to_string()).collect();
        let mut recording = speech.replay_hints(Hints::default());
        speech.recognize(&mut recording, warmup)?;
        speech.forget();
        let mut total = Duration::ZERO;
        let mut changed = 0;
        let mut errors = 0;
        for (i, (pcm, label)) in clips.iter().enumerate() {
            let mut recording = speech.replay_hints(Hints::default());
            let start = Instant::now();
            let result = speech.recognize(&mut recording, pcm)?;
            total += start.elapsed();
            speech.forget();
            errors += compare::errors(label, &compare::normalize(&result)).total();
            if count == 0 {
                base.push(result);
            } else {
                changed += usize::from(result != base[i]);
            }
        }
        println!(
            "names={count} clips={} audio_ms={} errors={errors} chars={characters} changed={changed} decode_us={}",
            clips.len(),
            samples * 1000 / RATE,
            total.as_micros()
        );
    }
    Ok(())
}
