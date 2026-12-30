//! Aggregate durations from existing consented clips. Never open audio, edits or transcripts.
use super::{Clip, MAX_FRAMES, RATE, owned, private};
use serde_json::Value;
use std::fmt::Write;
use std::os::unix::fs::MetadataExt;
use std::{fs, io, path::Path};

impl Clip {
    pub fn note_commit(&mut self, elapsed: Option<u64>) {
        if let Some(ms) = elapsed
            && let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&self.timing)
        {
            obj.insert("release_to_commit_ms".into(), Value::from(ms));
            self.timing = Value::Object(obj).to_string();
        }
    }
}

#[derive(Default)]
struct Durations {
    results: Vec<u64>,
    submissions: Vec<u64>,
}

// Ignore short taps when comparing elapsed time with recorded frames.
// The device can deliver a final buffer for up to 120 ms after release.
const MIN_CAPTURE_MS: u64 = 2_000;

#[derive(Default)]
struct Capture {
    buffers: Vec<u64>,
    signals: Vec<u64>,
    coverage: Vec<f64>,
}

impl Capture {
    fn add(&mut self, audio: u64, json: &Value) -> bool {
        let buffer = json["start_to_first_buffer_ms"].as_u64();
        let signal = json["first_signal_offset_ms"].as_u64().filter(|&ms| ms <= audio);
        let elapsed = json["start_to_stop_ms"].as_u64().filter(|&ms| ms >= MIN_CAPTURE_MS);
        self.buffers.extend(buffer);
        self.signals.extend(signal);
        if let Some(ms) = elapsed {
            self.coverage.push(100.0 * audio as f64 / ms as f64);
        }
        buffer.is_some() || signal.is_some() || elapsed.is_some()
    }

    fn report(&mut self, output: &mut String) {
        for (metric, values) in [
            ("Start to first device buffer", &mut self.buffers),
            ("First sustained signal in audio", &mut self.signals),
        ] {
            if values.is_empty() {
                continue;
            }
            values.sort_unstable();
            let _ = writeln!(
                output,
                "{metric}: {}, median {} ms, P95 {} ms",
                clips(values.len()),
                percentile(values, 50),
                percentile(values, 95)
            );
        }
        if !self.coverage.is_empty() {
            self.coverage.sort_unstable_by(f64::total_cmp);
            let _ = writeln!(
                output,
                "Audio / capture time (at least {} s): {}, minimum {:.1}%, median {:.1}%",
                MIN_CAPTURE_MS / 1_000,
                clips(self.coverage.len()),
                self.coverage[0],
                percentile(&self.coverage, 50)
            );
        }
    }
}

fn percentile<T: Copy>(sorted: &[T], p: usize) -> T {
    sorted[(p * sorted.len()).div_ceil(100) - 1]
}

fn clips(count: usize) -> String {
    if count == 1 { "1 clip".into() } else { format!("{count} clips") }
}

impl Durations {
    fn add(&mut self, json: &Value) -> bool {
        let result = json["stop_to_result_ms"].as_u64();
        let submission = json["release_to_commit_ms"].as_u64();
        self.results.extend(result);
        self.submissions.extend(submission);
        result.is_some() || submission.is_some()
    }

    fn line(&mut self, label: &str, output: &mut String) {
        for (metric, values) in [
            ("helper stop to result", &mut self.results),
            ("key release to Fcitx commit", &mut self.submissions),
        ] {
            if values.is_empty() {
                continue;
            }
            values.sort_unstable();
            let under = values.partition_point(|&v| v <= 250);
            let _ = writeln!(
                output,
                "{label}, {metric}: {}, median {} ms, P95 {} ms, {under} within 250 ms",
                clips(values.len()),
                percentile(values, 50),
                percentile(values, 95)
            );
        }
    }
}

fn read(file: &Path) -> Option<(u64, Value)> {
    let m = file.symlink_metadata().ok()?;
    if !m.is_file() || m.nlink() != 1 || !owned(&m) || m.len() > 4096 {
        return None;
    }
    let data: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    let length = data["audio_ms"].as_u64()?;
    if !(1..=MAX_FRAMES as u64 * 1000 / RATE as u64).contains(&length) {
        return None;
    }
    Some((length, data))
}

pub(super) fn report(path: &Path) -> io::Result<String> {
    if !path.try_exists()? {
        return Ok("No sample archive".into());
    }
    if !private(path) {
        return Err(io::Error::other("expected private sample directory"));
    }
    let mut groups: [Durations; 4] = Default::default();
    let mut capture = Capture::default();
    let mut skipped = 0;
    for item in fs::read_dir(path)? {
        let entry = item?;
        if !entry.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit) {
            continue;
        }
        let dir = entry.path();
        let Some((ms, data)) = private(&dir).then(|| read(&dir.join("timing.json"))).flatten() else {
            skipped += 1;
            continue;
        };
        let has_capture = capture.add(ms, &data);
        if !groups[3].add(&data) {
            skipped += usize::from(!has_capture);
            continue;
        }
        let group = match ms {
            ..5000 => 0,
            5000..15000 => 1,
            _ => 2,
        };
        groups[group].add(&data);
    }
    let mut output = String::new();
    for (group, label) in groups.iter_mut().zip(["<5 s", "5 to <15 s", "15+ s", "All"]) {
        group.line(label, &mut output);
    }
    capture.report(&mut output);
    let _ = write!(
        output,
        "{} without usable timing. Fcitx commit excludes application rendering.",
        clips(skipped)
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::super::write;
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, symlink};

    #[test]
    fn capture_separates_startup_from_signal_and_keeps_trailing_buffers() {
        let mut capture = Capture::default();
        let mut report = String::new();
        capture.report(&mut report);
        assert!(report.is_empty());
        assert!(!capture.add(
            1300,
            &serde_json::json!({
                "start_to_stop_ms": 1999, "start_to_first_buffer_ms": -1, "first_signal_offset_ms": 1301
            })
        ));
        assert!(capture.add(
            101,
            &serde_json::json!({
                "start_to_first_buffer_ms": 0, "start_to_stop_ms": 0, "first_signal_offset_ms": null
            })
        ));
        assert!(capture.add(
            1950,
            &serde_json::json!({
                "start_to_stop_ms": 2900, "start_to_first_buffer_ms": 31, "first_signal_offset_ms": 300
            })
        ));
        assert!(capture.add(2120, &serde_json::json!({"start_to_stop_ms": 2000})));
        assert!(capture.add(2970, &serde_json::json!({"start_to_stop_ms": 2900})));
        capture.report(&mut report);
        assert!(report.contains("first device buffer: 2 clips, median 0 ms, P95 31 ms"));
        assert!(report.contains("signal in audio: 1 clip, median 300 ms, P95 300 ms"));
        assert!(report.contains("at least 2 s): 3 clips, minimum 67.2%, median 102.4%"));
    }

    #[test]
    fn older_and_newer_clips_use_separate_denominators_without_reading_speech() {
        let dir = std::env::temp_dir().join(format!("kv-timing-{}", std::process::id()));
        let make = |p: &Path| fs::DirBuilder::new().mode(0o700).create(p).unwrap();
        make(&dir);
        for (i, ms) in [4999, 5000, 14999, 15000, 20000].into_iter().enumerate() {
            let folder = dir.join(i.to_string());
            make(&folder);
            let mut clip = Clip {
                timing: serde_json::json!({"audio_ms": ms, "stop_to_result_ms": 100 + i*50}).to_string(),
                ..Default::default()
            };
            clip.note_commit((i > 0).then_some(105 + i as u64 * 50));
            write(&folder.join("timing.json"), clip.timing.as_bytes()).unwrap();
        }
        make(&dir.join("5"));
        symlink(dir.join("0/timing.json"), dir.join("5/timing.json")).unwrap();
        symlink(dir.join("0"), dir.join("6")).unwrap();
        make(&dir.join("7"));
        write(&dir.join("7/timing.json"), b"{}").unwrap();
        make(&dir.join("8"));
        write(&dir.join("8/timing.json"), br#"{"audio_ms":3000,"start_to_stop_ms":4000}"#).unwrap();
        make(&dir.join("9"));
        write(&dir.join("9/timing.json"), br#"{"audio_ms":101}"#).unwrap();
        let report = report(&dir).unwrap();
        assert!(report.contains("All, helper stop to result: 5 clips, median 200 ms, P95 300 ms, 4 within"));
        assert!(
            report.contains("All, key release to Fcitx commit: 4 clips, median 205 ms, P95 305 ms, 2 within")
        );
        assert!(report.contains("15+ s, helper stop to result: 2 clips"));
        assert!(report.contains("minimum 75.0%, median 75.0%"));
        assert!(report.contains("4 clips without usable timing"));
        assert!(!report.contains("<5 s, key release"));
        fs::remove_dir_all(dir).unwrap();
    }
}
