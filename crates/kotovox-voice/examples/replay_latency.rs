//! Time the installed helper with one captured WAV. Do not print transcripts.
#[path = "../src/compare.rs"]
mod compare;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let helper = args.next().ok_or("missing helper")?;
    let dir = PathBuf::from(args.next().ok_or("missing clip directory")?);
    let wav = dir.join("audio.wav");
    let recorded = fs::read_to_string(dir.join("final.txt"))?;
    let raw = fs::read_to_string(dir.join("raw.txt"))?;
    let reference = compare::normalize(&recorded);
    println!("raw_equals_submission={} normalized_chars={}", raw == recorded, reference.len());
    // Test samples always have a 44-byte header and mono signed 16-bit frames.
    let frames = fs::metadata(&wav)?.len().checked_sub(44).ok_or("short clip")? / 2;
    let duration = Duration::from_secs_f64(frames as f64 / kotovox_speech::features::RATE as f64);
    // Captured files can include the audio arriving just after release.
    let hold = match fs::read(dir.join("timing.json")) {
        Ok(bytes) => {
            let json: serde_json::Value = serde_json::from_slice(&bytes)?;
            Duration::from_millis(json["start_to_stop_ms"].as_u64().ok_or("missing stop time")?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => duration,
        Err(e) => return Err(e.into()),
    };
    let mut child =
        Command::new(helper).arg("--play").arg(wav).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
    let mut tx = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    for pass in 1..=3 {
        // Read previews during playback so a full pipe never stalls long recordings.
        let (elapsed, text) = std::thread::scope(|scope| -> std::io::Result<_> {
            writeln!(tx, "start")?;
            let release = scope.spawn(|| -> std::io::Result<_> {
                std::thread::sleep(hold);
                let start = Instant::now();
                writeln!(tx, "stop")?;
                Ok(start)
            });
            for line in lines.by_ref() {
                let line = line?;
                if let Some(text) = line.strip_prefix("final\t") {
                    let end = Instant::now();
                    let start = release.join().map_err(|_| std::io::Error::other("timer failed"))??;
                    return Ok((end.duration_since(start), text.to_owned()));
                }
                if line.starts_with("error") {
                    return Err(std::io::Error::other("replay failed"));
                }
            }
            Err(std::io::Error::other("helper exited"))
        })?;
        println!(
            "pass {pass} audio_ms={} hold_ms={} stop_to_final_ms={} matches_submission={} normalized_edits={}",
            duration.as_millis(),
            hold.as_millis(),
            elapsed.as_millis(),
            text == recorded,
            compare::distance(&reference, &compare::normalize(&text))
        );
    }
    drop(tx);
    if !child.wait()?.success() {
        return Err("helper failed".into());
    }
    Ok(())
}
