//! Character error rate and exact name matches on local WAV files. Only totals are printed.

use super::audio;
use super::speech::{Speech, TopicReplay};
use kotovox_core::config::Paths;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};
#[cfg(test)]
mod conversation;
mod manifest;
#[cfg(test)]
mod pronunciation;
#[cfg(test)]
pub(crate) mod speaker;

#[derive(Default)]
struct Totals {
    files: usize,
    errors: compare::Errors,
    missed: usize,
    characters: usize,
}

impl Totals {
    fn add(&mut self, reference: &[char], heard: &[char], errors: compare::Errors) {
        self.files += 1;
        self.missed += usize::from(heard.is_empty());
        self.errors.substitutions += errors.substitutions;
        self.errors.deletions += errors.deletions;
        self.errors.insertions += errors.insertions;
        self.characters += reference.len();
    }

    fn report(&self, name: &str) -> std::io::Result<()> {
        if self.characters != 0 {
            writeln!(
                std::io::stdout(),
                "{name}: {} files, {} edits / {} characters, CER {:.2}%",
                self.files,
                self.errors.total(),
                self.characters,
                self.errors.total() as f64 * 100.0 / self.characters as f64
            )?;
            writeln!(
                std::io::stdout(),
                "  {} substitutions, {} deletions ({:.2}%), {} insertions, {} missed clips",
                self.errors.substitutions,
                self.errors.deletions,
                self.errors.deletions as f64 * 100. / self.characters as f64,
                self.errors.insertions,
                self.missed,
            )?;
        }
        Ok(())
    }
}

#[path = "compare.rs"]
pub(crate) mod compare;
use compare::normalize;

/// Match literal text without cutting into an ASCII identifier.
pub(crate) fn has_name(text: &str, name: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    !name.is_empty()
        && text.match_indices(name).any(|(i, _)| {
            (!name.starts_with(part) || !text[..i].ends_with(part))
                && (!name.ends_with(part) || !text[i + name.len()..].starts_with(part))
        })
}

/// A literal empty second column marks a clip with no speech. Reject missing
/// columns and punctuation-only references instead of silently relabelling them.
/// The optional target is only for scoring. Never feed it to the model.
fn row(line: &str) -> Option<(&str, &str, Option<&str>)> {
    let mut fields = line.split('\t');
    let (file, reference) = (fields.next()?, fields.next()?);
    let target = fields.next().filter(|s| !s.is_empty());
    if file.is_empty()
        || fields.next().is_some()
        || (!reference.is_empty() && !reference.chars().any(char::is_alphanumeric))
        || target.is_some_and(|n| !kotovox_core::latin::acceptable(n) || !has_name(reference, n))
    {
        return None;
    }
    Some((file, reference, target))
}

#[derive(Default)]
struct Scores {
    all: Totals,
    chinese: Totals,
    density: [Totals; 3],
    matches: usize,
    names: usize,
    negatives: usize,
    replacements: usize,
    controls: usize,
    false_outputs: usize,
}

impl Scores {
    fn add(
        &mut self,
        reference: &str,
        target: Option<&str>,
        avoid: Option<&str>,
        heard: &str,
        samples: usize,
    ) {
        if reference.is_empty() {
            self.controls += 1;
            // Even punctuation would insert unwanted text into the field.
            self.false_outputs += usize::from(!heard.is_empty());
            return;
        }
        if let Some(target) = target {
            self.names += 1;
            self.matches += usize::from(has_name(heard, target));
        }
        if let Some(avoid) = avoid {
            self.negatives += 1;
            self.replacements +=
                usize::from(has_name(&heard.to_ascii_lowercase(), &avoid.to_ascii_lowercase()));
        }
        let reference = normalize(reference);
        let heard = normalize(heard);
        let errors = compare::errors(&reference, &heard);
        self.all.add(&reference, &heard, errors);
        if reference.iter().all(|c| ('\u{3400}'..='\u{9fff}').contains(c)) {
            self.chinese.add(&reference, &heard, errors);
            // Use the reference and the entire audio duration, including
            // pauses. Dropping words must never move a clip to a slower
            // group. A few characters give very unstable rates.
            if reference.len() >= 8 {
                let scaled = reference.len() as u128 * u128::from(audio::RATE);
                let group = [5, 6].partition_point(|&rate| scaled >= rate * samples as u128);
                self.density[group].add(&reference, &heard, errors);
            }
        }
    }

    fn report(&self) -> std::io::Result<()> {
        self.all.report("All")?;
        self.chinese.report("Han references")?;
        for (totals, band) in self.density.iter().zip(["<5", "5 to <6", ">=6"]) {
            totals.report(&format!("Han references (8+, {band} chars/s including pauses)"))?;
        }
        if self.names > 0 {
            writeln!(std::io::stdout(), "Exact names: {}/{}", self.matches, self.names)?;
        }
        if self.negatives > 0 {
            writeln!(std::io::stdout(), "Unwanted terms: {}/{}", self.replacements, self.negatives)?;
        }
        if self.controls > 0 {
            writeln!(
                std::io::stdout(),
                "Output on no-speech clips: {}/{}",
                self.false_outputs,
                self.controls
            )?;
        }
        Ok(())
    }
}

/// Use the live recording path at a fixed cadence, independent of CPU speed.
/// Only the final call is timed as a tail. Device and rendering delays are excluded.
fn recognize(
    speech: &mut Speech,
    samples: &[f32],
    stream: bool,
    field: usize,
    history: &mut Option<TopicReplay>,
) -> super::CliResult<(String, Duration)> {
    let recording = match history {
        Some(previous) => previous.begin(speech, field)?,
        None => speech.begin(None),
    };
    let (heard, tail) = decode(speech, recording, samples, stream)?;
    if let Some(previous) = history {
        previous.submitted(&heard);
    }
    Ok((heard, tail))
}

fn decode(
    speech: &mut Speech,
    mut recording: kotovox_speech::recording::Recording,
    samples: &[f32],
    stream: bool,
) -> super::CliResult<(String, Duration)> {
    let mut audio = Vec::new();
    let final_input = if stream {
        let mut chunks = samples.chunks(audio::RATE as usize).peekable();
        while let Some(next) = chunks.next() {
            audio.extend_from_slice(next);
            if chunks.peek().is_some() {
                speech.preview(&mut recording, &audio, &|| false)?;
                recording.release(&mut audio);
            }
        }
        &audio
    } else {
        samples
    };
    let start = Instant::now();
    let heard = speech.hear(&mut recording, final_input)?;
    let tail = start.elapsed();
    speech.forget();
    Ok((heard, tail))
}

/// Each line contains a WAV path, a reference transcript and optionally a name to score.
pub fn run(path: &Path, flags: &[String]) -> super::CliResult {
    let manifest::Options { stock, stream, split, check, topics } = manifest::Options::parse(flags)?;
    let manifest = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let folder = path.parent().unwrap_or(Path::new("."));
    let rows = manifest::load(&manifest, split, check, |file| audio::read_wav(&folder.join(file)))?;
    if check {
        writeln!(std::io::stdout(), "Checked {} labeled clips. No recognition performed.", rows.len())?;
        return Ok(());
    }
    let mut scores = Scores::default();
    let mut audio_seconds = 0.0;
    let mut elapsed = Duration::ZERO;
    let mut tails = Vec::new();
    let paths = Paths::from_env();
    let mut speech = if stock { Speech::stock(paths)? } else { Speech::load(paths)? };
    let mut history = topics.then(TopicReplay::default);
    for manifest::Item { file, text, target, avoid, line, fingerprint, field } in rows {
        let samples =
            audio::read_wav(&folder.join(file)).map_err(|_| format!("line {line}: unreadable WAV"))?;
        if samples.is_empty() {
            return Err(format!("line {line}: empty WAV").into());
        }
        if fingerprint.is_some_and(|id| id != manifest::fingerprint(&samples)) {
            return Err(format!("line {line}: audio changed during benchmark").into());
        }
        audio_seconds += samples.len() as f64 / f64::from(audio::RATE);
        let start = Instant::now();
        let (heard, tail) = recognize(&mut speech, &samples, stream, field, &mut history)?;
        elapsed += start.elapsed();
        tails.push(tail);
        scores.add(text, target, avoid, &heard, samples.len());
    }
    if audio_seconds == 0.0 {
        return Err("no audio to evaluate".into());
    }
    if stock {
        writeln!(std::io::stdout(), "Stock verbatim, personal and desktop hints disabled")?;
    }
    if let Some(previous) = history {
        writeln!(std::io::stdout(), "Prior decoded turns supplied topic hints on {} clips", previous.active)?;
    }
    scores.report()?;
    if stream {
        tails.sort_unstable();
        let at = |p: usize| tails[(p * tails.len()).div_ceil(100) - 1].as_secs_f64() * 1000.;
        writeln!(
            std::io::stdout(),
            "One-second previews, final decode only: median {:.2} ms, P95 {:.2} ms, max {:.2} ms",
            at(50),
            at(95),
            at(100)
        )?;
    }
    writeln!(
        std::io::stdout(),
        "{audio_seconds:.2} s audio, {:.2} s recognition, real-time factor {:.3}",
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() / audio_seconds
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use compare::distance;

    #[test]
    fn counts_unicode_edits_without_discarding_unexpected_latin_text() {
        let text = normalize("输入 Rust 2。");
        assert_eq!(text, normalize("输 入rust2"));
        assert_eq!(distance(&text, &normalize("输入 Rust")), 1);
        assert_eq!(distance(&normalize("语音"), &normalize("语因A")), 2);
        assert_eq!(distance(&[], &text), 7);
        assert_eq!(distance(&text, &[]), 7);
    }

    #[test]
    fn name_scoring_requires_exact_case_and_boundaries() {
        assert_eq!(row("a.wav\t你好"), Some(("a.wav", "你好", None)));
        let (_, _, name) = row("a.wav\t打开RiverDock项目\tRiverDock").unwrap();
        let name = name.unwrap();
        for text in ["riverdock", "River Dock", "RiverDock2", "MyRiverDock", "RiverDock_log"] {
            assert!(!has_name(text, name));
        }
        assert!(has_name("MyRiverDock 叫 RiverDock。", name));
        assert!(row("a.wav\tRiverDock\tRiver").is_none());
        assert!(row("a.wav\tRiverDock\tRiverDock\textra").is_none());
        assert!(row("a.wav\t。").is_none());
    }

    #[test]
    fn missed_speech_and_unwanted_terms_are_not_noise_or_name_matches() {
        let mut scores = Scores::default();
        scores.add(
            "看River Dock",
            Some("River Dock"),
            Some("RiverDock"),
            "看riverdock",
            audio::RATE as usize,
        );
        scores.add("留着", Some("留着"), None, "", audio::RATE as usize);
        scores.add("写Rust", Some("Rust"), Some("C++"), "写Rust", audio::RATE as usize);
        scores.add("打开", None, None, "快打开", audio::RATE as usize);
        assert_eq!((scores.replacements, scores.negatives, scores.matches, scores.names), (1, 2, 1, 3));
        assert_eq!((scores.all.missed, scores.controls), (1, 0));
        assert_eq!((scores.all.errors.deletions, scores.all.errors.insertions), (2, 1));
        assert!(has_name("试试16bit/44.1kHz吧", "16bit/44.1kHz"));
        assert!(!has_name("River Docking", "River Dock"));
        assert!(!has_name("River Dock", ""));
    }

    #[test]
    fn edit_breakdown_matches_a_full_levenshtein_matrix() {
        fn reference(a: &[char], b: &[char]) -> usize {
            let mut table = vec![vec![0; b.len() + 1]; a.len() + 1];
            for i in 0..=a.len() {
                for j in 0..=b.len() {
                    table[i][j] = if i == 0 || j == 0 {
                        i + j
                    } else {
                        let replace = table[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
                        replace.min(table[i - 1][j].min(table[i][j - 1]) + 1)
                    };
                }
            }
            table[a.len()][b.len()]
        }
        let words: Vec<_> = (1usize..64).map(|n| format!("{n:b}")[1..].chars().collect::<Vec<_>>()).collect();
        for a in &words {
            for b in &words {
                let e = compare::errors(a, b);
                assert_eq!(e.total(), reference(a, b));
                assert_eq!(a.len() + e.insertions, b.len() + e.deletions);
            }
        }
    }

    #[test]
    fn rate_uses_the_label_even_when_the_entire_clip_is_missed() {
        let mut scores = Scores::default();
        let reference = "请把桌子上的文件放回原处。";
        let rate = audio::RATE as usize;
        assert_eq!(normalize(reference).len(), 12);
        for samples in [12 * rate / 5 + 1, 12 * rate / 5, 2 * rate + 1, 2 * rate] {
            scores.add(reference, None, None, "", samples);
        }
        scores.add("太短", None, None, "太短", rate);
        scores.add("这个目录的名字叫 Rust", None, None, "Rust", rate);
        scores.add("", None, None, "噪声", rate);
        assert_eq!(scores.density.each_ref().map(|b| b.files), [1, 2, 1]);
        assert_eq!(scores.density[2].missed, 1);
        assert_eq!(scores.density[2].errors.deletions, 12);
        assert_eq!(scores.chinese.files, 5);
        assert_eq!(scores.all.files, 6);
        assert_eq!(scores.controls, 1);
    }

    #[test]
    fn noise_is_scored_separately_from_speech_and_exact_names() {
        assert_eq!(row("fan.wav\t"), Some(("fan.wav", "", None)));
        assert!(row("fan.wav").is_none());
        assert!(row("fan.wav\t ").is_none());
        assert!(row("fan.wav\t\tTest").is_none());
        let mut scores = Scores::default();
        for result in ["", "。", "Rain"] {
            scores.add("", None, None, result, audio::RATE as usize);
        }
        assert_eq!((scores.controls, scores.false_outputs), (3, 2));
        assert_eq!(scores.all.files, 0);
        scores.add("Lamp", Some("Lamp"), None, "lamp", audio::RATE as usize);
        scores.add("有雨", None, None, "下雨", audio::RATE as usize);
        assert_eq!((scores.all.files, scores.all.characters, scores.all.errors.total()), (2, 6, 1));
        assert_eq!((scores.chinese.files, scores.names, scores.matches), (1, 1, 0));
    }
}
