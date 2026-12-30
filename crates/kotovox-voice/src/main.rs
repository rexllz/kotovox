//! Speech to text on this computer. The input method starts it on first use and talks to it
//! through standard input and output, one line per message:
//!
//! ```text
//! <- before | hints | topic | whole | misheard | chosen   what to expect in the next recording, see `Hints`
//! <- transient        built-in vocabulary only, no sampling or learning
//! <- can-commit       opt in to the acknowledgement protocol for one request
//! <- submit-ms MS     optional release-to-commit duration before the acknowledgement
//! <- committed        frontend called commitString for the final reply
//! <- turn ID          attach this request to a field until feedback arrives
//! <- correct ID HEARD MEANT [at=BYTE]   confirmed edit, optional position within the turn
//! <- review ID STAGE [OFFSET ORIGINAL REPLACEMENT]...   optional replay annotation
//! <- start | stop | cancel
//! -> meter STATUS    microphone progress for the auxiliary panel only
//! -> partial TEXT     while speaking, may still change
//! -> final TEXT       once per recording, empty if nothing was said
//! -> error TEXT       instead of final
//! ```
//!
//! It opens no network connection, saves samples only by explicit opt-in, and leaves after an idle timeout.

mod audio;
mod bench;
mod learning;
mod meter;
use std::sync::Arc;
mod samples;
mod speech;
mod system;
mod text;

use audio::{Microphone, Playback, RATE, Source};
use kotovox_core::config::Paths;
use kotovox_core::dictation::{Feedback, Hints, TRANSIENT};
use kotovox_core::review::Review;
use kotovox_speech::recording::{Recording, is_silent};
use speech::Speech;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

const HELP: &str = "\
kotovox-voice: local speech to text

Usage:
  kotovox-voice                 Serve the input method on standard input and output.
  kotovox-voice --samples on|off|status|timing  Manage private samples or summarize timings.
  kotovox-voice --edits on|off|status|clear|bench  Manage or evaluate replacement samples.
  kotovox-voice --edits bench [--stock|--pronunciation]
                              Replay submitted edits without personal hints or with enabled templates.
  kotovox-voice --learn on|off|status|clear  Manage local pronunciation learning.
  kotovox-voice --status        Show this build, selected engine and private data switches.
  kotovox-voice --version       Show this helper's version and selected engine.
  kotovox-voice --engine        Show the selected dictation engine.
  kotovox-voice --file WAV...   Print the text of WAV files and the time taken.
  kotovox-voice --bench TSV [--stock] [--stream]  Score transcripts, exact names and no-speech controls.
                               --stock uses verbatim mode without personal or desktop hints.
                               --stream simulates one-second previews and times the final decode.
                               Add --split dev|test for a labeled, partitioned manifest.
                               With --stock and --split, --topics replays prior outputs in order.
  kotovox-voice --bench TSV --check  Validate both partitions without loading any model.
  kotovox-voice --play WAV      Serve, but hear this file instead of the microphone.
";

/// The model is released after this long without use.
const IDLE: Duration = Duration::from_secs(300);
// Keep scratch pages warm across a quick pause between two dictations.
const RELEASE_AFTER: Duration = Duration::from_secs(5);
/// Shorter recordings are an accidental tap.
const SHORTEST: usize = RATE as usize / 4;
// Start capture immediately but give a right-Alt shortcut time to cancel before
// paying for a cold model. The capture thread still collects every sample.
const FIRST_AUDIO: Duration = Duration::from_millis(100);
const PREVIEW: Duration = Duration::from_millis(400);
// Two quiet 20 ms frames are enough to try decoding in parallel with
// capture. We still wait for the device and check every trailing sample.
const GATED_END: usize = RATE as usize / 25;
/// Silence before the first word is only kept for this long.
const PATIENCE: usize = 20 * RATE as usize;

fn say(kind: &str, text: &str) {
    let line = text.replace(['\n', '\r', '\t'], " ");
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{kind}\t{line}").and_then(|()| out.flush()).is_err() {
        std::process::exit(0);
    }
}

type Input = std::sync::Arc<std::sync::Mutex<Option<Box<dyn Source + Send>>>>;

#[derive(Default)]
struct Request {
    hints: Option<Hints>,
    transient: bool,
    can_commit: bool,
    turn: u64,
}

impl Request {
    fn start(self, microphone: bool) -> (Vocabulary, bool, u64) {
        if self.transient {
            return (Vocabulary::BuiltIn, false, 0);
        }
        let live = microphone && self.can_commit;
        (Vocabulary::Personal(self.hints), live, if live { self.turn } else { 0 })
    }
}

enum Vocabulary {
    Personal(Option<Hints>),
    BuiltIn,
}

enum Event {
    Started(Result<Input, String>, Vocabulary, Option<samples::Consent>, u64, Arc<meter::Clock>),
    Committed(Option<u64>),
    Correction(Feedback),
    Review(Review),
    /// A finished answer can release the source before the tail deadline.
    Released(Sender<()>),
    Stopped(Result<Vec<f32>, String>),
    Cancelled,
}

/// Stop accepting audio once an answer is final. Otherwise let the last
/// sound in transit arrive, even if the decoder is busy or drops its reply.
fn drain(input: Input, send: &Sender<Event>, tail: Duration) -> Result<Vec<f32>, String> {
    let (ready, signal) = channel();
    send.send(Event::Released(ready.clone())).map_err(|_| "input closed")?;
    // Keep a sender alive. An unfinished preview will drop its copy while
    // waiting for Stopped, which must not shorten the capture window.
    let answered = signal.recv_timeout(tail).is_ok();
    drop(ready);
    let mut samples = Vec::new();
    let source = input.lock().map_err(|_| "capture stopped")?.take();
    if let Some(mut source) = source
        && !answered
    {
        source.append(&mut samples, true)?;
    }
    Ok(samples)
}

/// The command reader owns the capture lifetime. Model loading and slow previews
/// must never keep the microphone open after a cancellation or key release.
fn capture(lines: impl Iterator<Item = String>, send: Sender<Event>, play: Option<PathBuf>) {
    let mut active: Option<Result<Input, String>> = None;
    let mut request = Request::default();
    let mut timing = None;
    let mut submit_ms = None;
    for line in lines {
        // This optional metadata must be immediately adjacent to its acknowledgement.
        // On its own it can neither publish a clip nor authorize learning.
        let elapsed = submit_ms.take();
        if active.is_none()
            && let Some(value) = line.strip_prefix("submit-ms\t")
        {
            submit_ms = value.parse::<u64>().ok().filter(|ms| *ms <= IDLE.as_millis() as u64);
            continue;
        }
        if active.is_none() && line == TRANSIENT {
            request = Request { transient: true, ..Request::default() };
            continue;
        }
        if active.is_none() && line == "can-commit" {
            request.can_commit = true;
            continue;
        }
        if active.is_none() && line == "committed" {
            if send.send(Event::Committed(elapsed)).is_err() {
                return;
            }
            continue;
        }
        if active.is_none() && !request.transient {
            if let Some(id) = line.strip_prefix("turn\t") {
                request.turn = id.parse().unwrap_or(0);
                continue;
            }
            if let Some(edit) = Feedback::read(&line) {
                if play.is_none() && send.send(Event::Correction(edit)).is_err() {
                    return;
                }
                continue;
            }
            if let Some(review) = Review::read(&line) {
                if play.is_none() && send.send(Event::Review(review)).is_err() {
                    return;
                }
                continue;
            }
            let first = request.hints.is_none();
            if request.hints.get_or_insert_default().read(&line) {
                continue;
            }
            if first {
                request.hints = None;
            }
        }
        let event = match line.trim() {
            "start" if active.is_none() => {
                let (vocabulary, live, id) = std::mem::take(&mut request).start(play.is_none());
                let consent = if live { samples::Consent::current() } else { None };
                let clock = Arc::new(meter::Clock::new());
                timing = Some(clock.clone());
                let source: Result<Box<dyn Source + Send>, String> = match &play {
                    Some(path) => Playback::open(path).map(|p| Box::new(p) as _),
                    None => Microphone::open(clock.clone()).map(|m| Box::new(m) as _),
                };
                let input = source.map(|s| std::sync::Arc::new(std::sync::Mutex::new(Some(s))));
                active = Some(input.clone());
                Event::Started(input, vocabulary, consent, id, clock)
            }
            "stop" | "cancel" => {
                request = Request::default();
                let Some(input) = active.take() else { continue };
                if let Some(t) = timing.take() {
                    t.released();
                }
                if line.trim() == "cancel" {
                    if let Ok(input) = input
                        && let Ok(mut source) = input.lock()
                    {
                        source.take();
                    }
                    Event::Cancelled
                } else {
                    Event::Stopped(input.and_then(|input| drain(input, &send, audio::TAIL)))
                }
            }
            _ => continue,
        };
        if send.send(event).is_err() {
            return;
        }
    }
    // The parent may have disconnected in the middle of a recording.
    if let Some(Ok(input)) = active
        && let Ok(mut s) = input.lock()
    {
        s.take();
    }
}

#[derive(Default)]
struct Evidence<'a> {
    clip: Option<&'a mut samples::Clip>,
    learning: Option<&'a mut learning::Turn>,
}

/// Consume the new samples for one recording, leaving the input unlocked during inference.
fn record(
    events: &Receiver<Event>,
    speech: &mut Option<Speech>,
    input: Result<Input, String>,
    mut vocabulary: Vocabulary,
    evidence: Evidence<'_>,
    clock: &meter::Clock,
    mut emit: impl FnMut(&str, &str),
) {
    let Evidence { mut clip, mut learning } = evidence;
    let mut meter = meter::Meter::default();
    let mut problem = None;
    let input = input.map_err(|e| problem = Some(e)).ok();
    let mut recording: Option<Recording> = None;
    let mut provisional = None;
    let mut interrupted = false;
    let mut samples = Vec::new();
    let mut shown = String::new();
    let first_preview = Instant::now() + PREVIEW;
    let mut wait = FIRST_AUDIO;
    loop {
        let previous = samples.len();
        let event = events.recv_timeout(wait);
        let complete = match &event {
            Ok(Event::Released(ready)) => Some(ready.clone()),
            _ => None,
        };
        let released = complete.is_some();
        // A zero wait drains commands queued during startup only once.
        // A warm decoder still needs to notice when the device wakes up.
        // Collect this first signal sooner without decoding previews more often.
        wait = if released {
            IDLE
        } else if recording.is_none() && clock.elapsed() < Duration::from_secs(2) {
            FIRST_AUDIO
        } else {
            PREVIEW
        };
        let finished = match event {
            Ok(Event::Stopped(tail)) => {
                match tail {
                    Ok(tail) => samples.extend(tail),
                    Err(e) => problem = Some(e),
                }
                true
            }
            Ok(Event::Committed(_) | Event::Correction(_) | Event::Review(_)) => continue,
            Ok(Event::Cancelled) => {
                emit("final", "");
                return;
            }
            Ok(Event::Started(..)) | Err(RecvTimeoutError::Disconnected) => return,
            Ok(Event::Released(_)) | Err(RecvTimeoutError::Timeout) => {
                let Some(input) = &input else { continue };
                let Ok(mut source) = input.lock() else { continue };
                let Some(s) = source.as_mut() else { continue };
                if let Err(e) = s.append(&mut samples, false) {
                    problem = Some(e);
                    source.take();
                }
                false
            }
        };
        if let Some(e) = &problem {
            if finished {
                emit("error", e);
                return;
            }
            if !released {
                emit("meter", "⚠ Audio error");
            }
            wait = IDLE;
            continue;
        }
        if let Some(mark) = meter.push(&samples[previous..], clock)
            && !finished
            && !released
        {
            emit("meter", &mark);
        }
        if let Some(c) = clip.as_mut() {
            c.append(&samples[previous..]);
        }
        let tap = (finished || released) && samples.len() < SHORTEST;
        if recording.is_none() && (tap || is_silent(&samples)) {
            if finished {
                emit("final", "");
                return;
            }
            if samples.len() > PATIENCE {
                samples.drain(..samples.len() - SHORTEST);
            }
            continue;
        }
        let start = Instant::now();
        let mut hear = || -> Result<Option<(String, bool)>, String> {
            let speech = match &mut *speech {
                Some(speech) => speech,
                None => speech.insert(Speech::load(Paths::from_env())?),
            };
            let fresh = recording.is_none();
            let recording = recording.get_or_insert_with(|| {
                let mut recording = match &mut vocabulary {
                    Vocabulary::Personal(hints) => speech.begin(hints.take()),
                    Vocabulary::BuiltIn => speech.begin_transient(),
                };
                if let Some(turn) = learning.as_mut() {
                    turn.prepare(&mut recording);
                }
                recording
            });
            if fresh && !finished && !released {
                // Collect sound and any release or cancel queued during model load.
                return Ok(None);
            }
            // A noise gate may have closed just before release. Use the
            // existing preview path while the capture thread drains audio.
            // This never commits a word ahead of the tail.
            let gated = samples.ends_with(&[0.; GATED_END]);
            let over = (gated || released) && recording.is_over(&samples);
            let draining = released && !over;
            // A short gap can trip the noise gate before the last word
            // settles. Its preview cannot be reused even if more zeroes
            // arrive. Let release interrupt that work as well.
            let reusable_pause = gated && over;
            let reusable = provisional.take().filter(|_| samples[previous..].iter().all(|&s| s == 0.));
            // Do not restart an interrupted preview before its missing
            // tail arrives. A new syllable would invalidate it again.
            if draining && (!gated || interrupted) {
                return Ok(None);
            }
            let raw = match reusable {
                Some(raw) => raw,
                None if !released && !finished && !reusable_pause => {
                    let Some(raw) = speech.preview(recording, &samples, &|| clock.is_released())? else {
                        interrupted = true;
                        return Ok(None);
                    };
                    raw
                }
                None => speech.recognize(recording, &samples)?,
            };
            if draining {
                provisional = Some(raw);
                return Ok(None);
            }
            let done = finished || released;
            let text = speech.render(recording, &raw, done);
            if done {
                if let Some(c) = clip.as_mut() {
                    c.raw = raw;
                }
            } else if reusable_pause && raw.ends_with(['。', '？', '！', '.', '?', '!']) {
                // A preview can finish while release is queued. Preserve
                // it only while the device keeps sending exact silence.
                provisional = Some(raw);
            }
            recording.release(&mut samples);
            Ok(Some((text, done)))
        };
        match hear() {
            Ok(None) if released || clock.is_released() => wait = IDLE,
            Ok(None) => wait = first_preview.saturating_duration_since(Instant::now()),
            Ok(Some((text, true))) => {
                if let Some(ready) = complete {
                    // The answer on Released is already final. The reader
                    // may have hit its deadline and closed the source.
                    let _ = ready.send(());
                }
                if let (Some(turn), Some(r)) = (learning.as_mut(), recording.as_mut()) {
                    turn.finish(r, &text);
                }
                if let Some(c) = clip.as_mut() {
                    c.timing = meter.summary(clock);
                    c.submitted = text.replace(['\n', '\r', '\t'], " ");
                }
                emit("final", &text);
                return;
            }
            Ok(Some((text, _))) => {
                if !clock.is_released() && text != shown {
                    emit("partial", &text);
                    shown = text;
                }
                // Use at most a third of the time for previews, whatever the computer.
                wait = PREVIEW.max(start.elapsed() * 2);
            }
            Err(e) if finished => {
                emit("error", &e);
                return;
            }
            Err(e) => {
                problem = Some(e);
                if let Some(input) = &input
                    && let Ok(mut source) = input.lock()
                {
                    source.take();
                }
                wait = IDLE;
            }
        }
    }
}

// The encoder drops temporary tensors after each pass. The system allocator
// can retain hundreds of MiB until the helper exits, even after a short clip.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn release_pages() {
    // SAFETY: glibc only releases free pages. malloc_trim is thread-safe,
    // takes a size, and neither reads nor invalidates live Rust buffers.
    unsafe { libc::malloc_trim(0) };
}

// Reclaim once during a quiet interval. A new command takes priority. Include
// the time spent reclaiming in the normal idle timeout, even on a busy host.
fn wait_for_command<T>(
    events: &Receiver<T>,
    reclaim: &mut Option<impl FnOnce()>,
    delay: Duration,
    idle: Duration,
) -> Result<T, RecvTimeoutError> {
    if reclaim.is_none() || idle <= delay {
        return events.recv_timeout(idle);
    }
    let start = Instant::now();
    match events.recv_timeout(delay) {
        Err(RecvTimeoutError::Timeout) => {
            if let Some(release) = reclaim.take() {
                release();
            }
            events.recv_timeout(idle.saturating_sub(start.elapsed()))
        }
        other => other,
    }
}

fn serve(play: Option<PathBuf>) {
    let (send, events) = channel();
    std::thread::spawn(move || capture(std::io::stdin().lock().lines().map_while(Result::ok), send, play));
    let mut speech = None;
    let mut pending: Option<(samples::Clip, samples::Consent, u64)> = None;
    let mut archive = samples::edits::Archive::default();
    let mut history = learning::History::new(Paths::from_env().pronunciations());
    let mut turn = None;
    let mut reclaim: Option<fn()> = None;
    while let Ok(event) = wait_for_command(&events, &mut reclaim, RELEASE_AFTER, IDLE) {
        if let Event::Committed(elapsed) = event {
            if let Some(t) = turn.take() {
                history.commit(t);
            }
            if let Some((mut clip, consent, id)) = pending.take() {
                clip.note_commit(elapsed);
                if archive.commit(clip, consent, id).is_err() {
                    eprintln!("kotovox-voice: could not store test sample");
                }
            }
        } else if let Event::Correction(edit) = event {
            if history.learn(edit).is_err() {
                eprintln!("kotovox-voice: could not update a pronunciation");
            }
        } else if let Event::Review(update) = event {
            if archive.review(update).is_err() {
                eprintln!("kotovox-voice: could not update edit sample");
            }
        } else if let Event::Started(input, vocabulary, consent, id, clock) = event {
            pending = consent.map(|c| (samples::Clip::default(), c, id));
            turn = history.begin(id);
            let evidence = Evidence { clip: pending.as_mut().map(|p| &mut p.0), learning: turn.as_mut() };
            record(&events, &mut speech, input, vocabulary, evidence, &clock, say);
            if pending.as_ref().is_some_and(|p| p.0.submitted.is_empty()) {
                pending = None;
            }
            if let Some(speech) = &mut speech {
                speech.forget();
                #[cfg(all(target_os = "linux", target_env = "gnu"))]
                {
                    reclaim = Some(release_pages);
                }
            }
        }
    }
}

type CliResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn transcribe(files: &[String]) -> CliResult {
    let start = Instant::now();
    let mut speech = Speech::load(Paths::from_env())?;
    // The first recording also finds out how well known each name is.
    speech.begin(None);
    eprintln!("loaded in {:.2} s", start.elapsed().as_secs_f32());
    let mut out = std::io::stdout().lock();
    for file in files {
        let samples = audio::read_wav(file.as_ref())?;
        let mut recording = speech.begin(None);
        let start = Instant::now();
        let text = speech.hear(&mut recording, &samples)?;
        let seconds = samples.len() as f32 / RATE as f32;
        writeln!(out, "{file}\t{seconds:.1} s\t{} ms\t{text}", start.elapsed().as_millis())?;
        speech.forget();
    }
    Ok(())
}

fn engine() -> &'static str {
    "verbatim"
}

fn version() -> String {
    let version = kotovox_core::config::build_version(option_env!("KOTOVOX_REVISION"));
    format!("Kotovox Voice {version} [{}]", engine())
}

fn settings(paths: &Paths, mut out: impl Write) -> CliResult {
    let (samples, edits) = samples::settings(&paths.samples());
    let mut complete = true;
    for (name, enabled) in [
        ("Pronunciation learning", learning::setting(&paths.pronunciations())),
        ("Dictation samples", samples),
        ("Edit samples", edits),
    ] {
        let value = match enabled {
            Some(true) => "on",
            Some(false) => "off",
            None => {
                complete = false;
                "unavailable"
            }
        };
        writeln!(out, "{name:<24}{value}")?;
    }
    if !complete {
        return Err("could not verify every switch, check private state files and permissions".into());
    }
    Ok(())
}

fn status() -> CliResult {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", version())?;
    settings(&Paths::from_env(), out)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result: CliResult = match args.first().map(String::as_str) {
        None => {
            serve(None);
            Ok(())
        }
        Some("--play") if args.len() == 2 => {
            serve(Some(PathBuf::from(&args[1])));
            Ok(())
        }
        Some("--samples") if args.len() == 2 => samples::command(&args[1]).map_err(Into::into),
        Some("--edits") => samples::edits::command(&args[1..]),
        Some("--learn") if args.len() == 2 => learning::command(&args[1]).map_err(Into::into),
        Some("--file") if args.len() > 1 => transcribe(&args[1..]),
        Some("--engine") if args.len() == 1 => {
            writeln!(std::io::stdout(), "{}", engine()).map_err(Into::into)
        }
        Some("--status") if args.len() == 1 => status(),
        Some("--version" | "-V") if args.len() == 1 => {
            writeln!(std::io::stdout(), "{}", version()).map_err(Into::into)
        }
        Some("--bench") if args.len() >= 2 => bench::run(args[1].as_ref(), &args[2..]),
        Some("--help" | "-h") => std::io::stdout().write_all(HELP.as_bytes()).map_err(Into::into),
        _ => Err("unknown arguments, try --help".into()),
    };
    if let Err(e) = result {
        if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe) {
            return;
        }
        eprintln!("kotovox-voice: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;
    use kotovox_speech::names::Names;
    use kotovox_speech::{Ears, Error, Heard};
    use std::sync::{Arc, Mutex};

    /// Hears how many seconds were spoken, and keeps a list.
    #[derive(Clone, Default)]
    struct Counter(Arc<Mutex<Vec<String>>>);
    impl Ears for Counter {
        fn hear(&mut self, samples: &[f32], _: &str, _: &mut Names) -> Result<Heard, Error> {
            let text = format!("{:.1}s", samples.len() as f32 / RATE as f32);
            self.0.lock().unwrap().push(text.clone());
            Ok(Heard { text, ..Heard::default() })
        }
    }

    fn nowhere() -> Paths {
        Paths { data: "/none".into(), config: "/none".into(), memory: "/none".into() }
    }

    #[test]
    fn queued_commands_postpone_reclaiming_until_the_next_pause() {
        let (send, events) = channel();
        let mut reclaim = Some(|| send.send(3).unwrap());
        let idle = Duration::from_secs(1);
        send.send(1).unwrap();
        send.send(2).unwrap();
        for expected in 1..=3 {
            assert_eq!(wait_for_command(&events, &mut reclaim, Duration::ZERO, idle), Ok(expected));
            assert_eq!(reclaim.is_some(), expected < 3);
        }
        assert_eq!(events.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
    }

    #[test]
    fn expiry_and_shutdown_do_not_wait_for_a_cleanup() {
        let (send, events) = channel::<()>();
        let mut reclaim = Some(|| panic!("the process is already about to exit"));
        assert_eq!(
            wait_for_command(&events, &mut reclaim, RELEASE_AFTER, Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        );
        drop(send);
        assert_eq!(
            wait_for_command(&events, &mut reclaim, RELEASE_AFTER, IDLE),
            Err(RecvTimeoutError::Disconnected)
        );
    }

    fn replies(steps: Vec<Event>, speech: &mut Option<Speech>) -> Vec<String> {
        let (tx, rx) = channel();
        steps.into_iter().for_each(|step| tx.send(step).unwrap());
        drop(tx);
        let mut replies = Vec::new();
        record(
            &rx,
            speech,
            Ok(Input::default()),
            Vocabulary::Personal(None),
            Evidence::default(),
            &meter::Clock::new(),
            |kind, text| replies.push(format!("{kind} {text}")),
        );
        replies
    }

    #[test]
    fn empty_recordings_reply_once_without_loading_a_model() {
        for (steps, expected) in [
            (vec![Event::Cancelled], "final "),
            (
                vec![Event::Released(channel().0), Event::Stopped(Ok([0.5, -0.5].repeat(SHORTEST / 2 - 1)))],
                "final ",
            ),
            (vec![Event::Released(channel().0), Event::Stopped(Ok(vec![0.0; RATE as usize]))], "final "),
            (vec![Event::Stopped(Err("device busy".into()))], "error device busy"),
        ] {
            let mut speech = None;
            assert_eq!(replies(steps, &mut speech), [expected]);
            assert!(speech.is_none());
        }
    }

    #[test]
    fn a_short_utterance_in_the_final_audio_is_recognized() {
        let mut speech = Some(Speech::new(Box::new(Counter::default()), nowhere(), 1));
        let steps =
            vec![Event::Released(channel().0), Event::Stopped(Ok([0.1, -0.1].repeat(RATE as usize / 2)))];
        assert_eq!(replies(steps, &mut speech), ["final 1.0s"]);
    }

    #[test]
    fn waiting_for_the_meter_does_not_trim_the_first_sound() {
        let second = RATE as usize;
        let mut samples = vec![0.; second / 2];
        // A faint onset below the display threshold still belongs to the decoder.
        samples.extend([0.00004, -0.00004].repeat(second / 20));
        samples.extend([0.1, -0.1].repeat(second / 5));
        let mut speech = Some(Speech::new(Box::new(Counter::default()), nowhere(), 1));
        let (tx, rx) = channel();
        tx.send(Event::Stopped(Ok(samples))).unwrap();
        let mut clip = samples::Clip::default();
        record(
            &rx,
            &mut speech,
            Ok(Input::default()),
            Vocabulary::Personal(None),
            Evidence { clip: Some(&mut clip), ..Default::default() },
            &meter::Clock::new(),
            |_, _| {},
        );
        let timing: serde_json::Value = serde_json::from_str(&clip.timing).unwrap();
        assert_eq!(timing["first_signal_offset_ms"], 600);
        assert_eq!(timing["audio_ms"], 1000);
        assert_eq!(clip.raw, "1.0s");
    }

    struct Sound(Vec<f32>);
    impl Source for Sound {
        fn append(&mut self, samples: &mut Vec<f32>, _: bool) -> Result<(), String> {
            samples.append(&mut self.0);
            Ok(())
        }
    }

    #[test]
    fn only_an_explicit_final_answer_can_end_capture_before_the_deadline() {
        for answered in [true, false] {
            let source: Box<dyn Source + Send> = Box::new(Sound(vec![0.25, -0.5]));
            let input = Arc::new(Mutex::new(Some(source)));
            let (send, events) = channel();
            let tail = if answered { Duration::from_secs(5) } else { Duration::from_millis(10) };
            let received = std::thread::spawn(move || {
                let Ok(Event::Released(ready)) = events.recv() else { panic!("missing release") };
                if answered {
                    ready.send(()).unwrap();
                }
            });
            let start = Instant::now();
            let samples = drain(input.clone(), &send, tail).unwrap();
            assert!(input.lock().unwrap().is_none());
            received.join().unwrap();
            if answered {
                assert!(samples.is_empty());
            } else {
                assert!(start.elapsed() >= tail);
                assert_eq!(samples, [0.25, -0.5]);
            }
        }
    }

    #[test]
    fn release_during_a_preview_keeps_the_whole_utterance_and_emits_one_final() {
        struct Releasing {
            clock: Arc<meter::Clock>,
            tx: std::sync::mpsc::Sender<Event>,
            counter: Counter,
        }
        impl Ears for Releasing {
            fn hear(&mut self, samples: &[f32], before: &str, names: &mut Names) -> Result<Heard, Error> {
                self.counter.hear(samples, before, names)
            }

            fn hear_until(
                &mut self,
                samples: &[f32],
                before: &str,
                names: &mut Names,
                stop: &dyn Fn() -> bool,
            ) -> Result<Option<Heard>, Error> {
                if !self.clock.is_released() {
                    assert!(!stop());
                    self.clock.released();
                    self.tx.send(Event::Released(channel().0)).unwrap();
                    let tail = [0.2, -0.2].repeat(RATE as usize / 20);
                    self.tx.send(Event::Stopped(Ok(tail))).unwrap();
                    assert!(stop());
                    return Ok(None);
                }
                assert!(!stop());
                self.hear(samples, before, names).map(Some)
            }
        }
        // Also release while the gate is closed but the last word is
        // still unsettled. In both cases a final syllable is in transit.
        for gap in [0, RATE as usize / 10, 3 * RATE as usize / 10] {
            let (tx, rx) = channel();
            let clock = Arc::new(meter::Clock::new());
            let counter = Counter::default();
            let ears = Releasing { clock: clock.clone(), tx, counter: counter.clone() };
            let mut speech = Some(Speech::new(Box::new(ears), nowhere(), 1));
            let mut sound = [0.3, -0.3].repeat(RATE as usize / 2);
            sound[RATE as usize - gap..].fill(0.);
            let source: Box<dyn Source + Send> = Box::new(Sound(sound));
            let input: Input = Arc::new(Mutex::new(Some(source)));
            let mut replies = Vec::new();
            let mut clip = samples::Clip::default();
            record(
                &rx,
                &mut speech,
                Ok(input),
                Vocabulary::Personal(None),
                Evidence { clip: Some(&mut clip), ..Default::default() },
                &clock,
                |kind, text| {
                    if kind != "meter" {
                        replies.push(format!("{kind} {text}"));
                    }
                },
            );
            assert_eq!(replies, ["final 1.1s"]);
            assert_eq!(*counter.0.lock().unwrap(), ["1.1s"]);
            assert_eq!(clip.raw, "1.1s");
            assert_eq!(clip.submitted, clip.raw);
            let timing: serde_json::Value = serde_json::from_str(&clip.timing).unwrap();
            assert_eq!(timing["audio_ms"], 1100);
        }
    }

    #[test]
    fn a_quiet_end_needs_no_waiting() {
        let second = RATE as usize;
        let sound = |level: f32, size: usize| [level, -level].repeat(size / 2);
        // Even if nothing but silence follows, the last word was not over yet.
        let cut = || vec!["1.1s"];
        for (silence, floor, tail, heard) in [
            (second / 2, 0.001, 0.3, vec!["1.5s"]),
            (0, 0., 0.001, cut()),
            (0, 0., 0.3, cut()),
            (second / 10, 0., 0., vec!["1.1s"]),
            (second / 10, 0., 0.3, vec!["1.1s", "1.2s"]),
            (second / 10, 0., f32::EPSILON, vec!["1.1s", "1.2s"]),
            (second / 10, 0.001, 0., vec!["1.2s"]),
            // A 300 ms gap is still within the decoder's late-word window.
            (3 * second / 10, 0., 0.3, vec!["1.3s", "1.4s"]),
            (3 * second / 10, 0., 0., vec!["1.3s"]),
        ] {
            let spoken = [sound(0.3, second), sound(floor, silence)].concat();
            let source: Box<dyn Source + Send> = Box::new(Sound(spoken));
            let input: Input = Arc::new(Mutex::new(Some(source)));
            let counter = Counter::default();
            let mut speech = Some(Speech::new(Box::new(counter.clone()), nowhere(), 1));
            let (tx, rx) = channel();
            let (ready, signal) = channel();
            tx.send(Event::Released(ready)).unwrap();
            tx.send(Event::Stopped(Ok(sound(tail, second / 10)))).unwrap();
            let mut replies = Vec::new();
            let mut clip = samples::Clip::default();
            record(
                &rx,
                &mut speech,
                Ok(input),
                Vocabulary::Personal(None),
                Evidence { clip: Some(&mut clip), ..Default::default() },
                &meter::Clock::new(),
                |kind, text| replies.push(format!("{kind} {text}")),
            );
            assert_eq!(&clip.raw, heard.last().unwrap());
            assert_eq!(signal.try_recv().is_ok(), silence == second / 2);
            assert_eq!(clip.submitted, clip.raw);
            assert_eq!(*counter.0.lock().unwrap(), heard);
            assert_eq!(replies, [format!("final {}", heard.last().unwrap())]);
            let timing: serde_json::Value = serde_json::from_str(&clip.timing).unwrap();
            if silence == second / 10 {
                assert_eq!(timing["audio_ms"], 1200);
            }
        }
    }

    #[test]
    fn submission_timing_requires_its_own_adjacent_acknowledgement() {
        let commands = [
            "committed",
            "submit-ms\t119",
            "committed",
            "committed",
            "submit-ms\t3",
            "can-commit",
            "committed",
            "submit-ms\t-1",
            "committed",
            "submit-ms\t99999999",
            "committed",
        ];
        let (send, events) = channel();
        capture(commands.into_iter().map(String::from), send, None);
        for ms in [None, Some(119), None, None, None, None] {
            assert!(matches!(events.recv(), Ok(Event::Committed(v)) if v == ms));
        }
        assert!(events.recv().is_err());
    }

    #[test]
    fn transient_request_ignores_prior_hints_and_never_authorizes_storage() {
        let mut request = Request {
            transient: true,
            hints: Some(Hints { before: "RiverNest".into(), ..Hints::default() }),
            can_commit: true,
            turn: 10,
        };
        assert!(matches!(std::mem::take(&mut request).start(true), (Vocabulary::BuiltIn, false, 0)));
        assert!(matches!(request.start(true), (Vocabulary::Personal(None), false, 0)));
    }

    #[test]
    fn cancel_and_disconnect_close_capture_even_before_inference_starts() {
        let home = support::Home::new();
        let path = home.0.join("tap.wav");
        let mut wav = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
        wav.extend(RATE.to_le_bytes());
        wav.extend((2 * RATE).to_le_bytes());
        wav.extend(b"\x02\0\x10\0data\x04\0\0\0\0\0\0\0");
        std::fs::write(&path, wav).unwrap();
        let (send, events) = channel();
        let (before, hints) = ("before\t打开", "hints\tRiverNest\tTideBridge");
        let commands = [
            "can-commit",
            "turn\t47",
            before,
            hints,
            "start",
            "cancel",
            "correct\t47\told\tnew",
            "review\t47\tsent\t0\told\tnew",
            before,
            TRANSIENT,
            "can-commit",
            hints,
            "start",
            "cancel",
            hints,
            "cancel",
            "start",
            "cancel",
            "hints\t\t",
            "start",
        ];
        capture(commands.into_iter().map(String::from), send, Some(path));
        let check_closed = |expected: Option<&[&str]>| {
            let Event::Started(Ok(input), Vocabulary::Personal(hints), None, 0, _) = events.recv().unwrap()
            else {
                panic!("expected input")
            };
            assert!(input.lock().unwrap().is_none());
            let read = |lines: &[&str]| {
                let mut hints = Hints::default();
                assert!(lines.iter().all(|l| hints.read(l)));
                hints
            };
            assert_eq!(hints, expected.map(read));
        };
        check_closed(Some(&[before, hints]));
        assert!(matches!(events.recv(), Ok(Event::Cancelled)));
        assert!(matches!(events.recv(), Ok(Event::Started(Ok(_), Vocabulary::BuiltIn, None, 0, _))));
        assert!(matches!(events.recv(), Ok(Event::Cancelled)));
        check_closed(None);
        assert!(matches!(events.recv(), Ok(Event::Cancelled)));
        // No hints are different from hints that are empty.
        check_closed(Some(&[]));
        assert!(events.recv().is_err());
    }
}
