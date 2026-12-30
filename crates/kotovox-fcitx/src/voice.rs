//! Talks to the `kotovox-voice` process over a socket pair, one line per message.
//!
//! The process starts with the first use and ends by itself when idle, so voice input costs
//! nothing until it is needed, and a crash in the speech engine cannot reach fcitx5.

mod consent;
pub use consent::Consent;
use consent::Turns;
use kotovox_core::{config::Paths, dictation::Feedback, review::Review, session::Session};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

const NONE: u32 = 0;
const PARTIAL: u32 = 1;
const FINAL: u32 = 2;
const ERROR: u32 = 3;
const CLOSED: u32 = 4;
const METER: u32 = 5;

#[derive(Default, PartialEq, Eq, Debug)]
enum Phase {
    #[default]
    Idle,
    Recording,
    Finishing,
}

#[derive(Default)]
pub struct Voice {
    link: Option<Helper>,
    buffer: Vec<u8>,
    text: String,
    /// Results of cancelled recordings still to come.
    ignore: usize,
    phase: Phase,
    // Only measure opted-in recordings. The final application paint is outside Fcitx.
    measure: bool,
    released: Option<Instant>,
}

struct Helper {
    child: Child,
    stream: UnixStream,
    executable: Option<(u64, u64)>,
    turns: Turns,
}

// The installer publishes by rename. Compare the launcher itself so test wrappers
// and scripts can exec a different program without forcing a reload on every use.
fn identity(path: &Path) -> Option<(u64, u64)> {
    if !path.is_absolute() {
        return None;
    }
    std::fs::metadata(path).ok().map(|file| (file.dev(), file.ino()))
}

fn program() -> PathBuf {
    if let Some(path) = std::env::var_os("KOTOVOX_VOICE") {
        return path.into();
    }
    let own = std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin/kotovox-voice"));
    own.filter(|p| p.exists()).unwrap_or_else(|| "kotovox-voice".into())
}

impl Voice {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn start(&mut self, request: &str, turn: u64, consent: Consent) -> i32 {
        let fd = self.start_with(&program(), request);
        self.measure = consent.capture() && fd >= 0;
        self.released = None;
        if let Some(h) = &mut self.link {
            h.turns.begin(turn, consent);
        }
        fd
    }

    fn start_with(&mut self, path: &Path, request: &str) -> i32 {
        self.stop(true);
        // Check only between recordings. Closing our socket releases the old helper
        // in the background without a signal or a restart of the input method.
        let executable = identity(path);
        if self.link.as_ref().is_some_and(|h| h.executable != executable) {
            self.close();
        }
        // An idle process may have ended since the last use, so try a second time.
        for _ in 0..2 {
            if self.link.is_none() {
                match Self::spawn(path, executable) {
                    Ok(link) => self.link = Some(link),
                    Err(e) => {
                        eprintln!("kotovox: cannot start voice input: {e}");
                        return -1;
                    }
                }
                self.buffer.clear();
                self.ignore = 0;
            }
            if self.send(request) {
                self.phase = Phase::Recording;
                return self.link.as_ref().map_or(-1, |h| h.stream.as_raw_fd());
            }
        }
        -1
    }

    /// Acknowledge the most recent final reply on its own connection.
    pub fn committed(&mut self) {
        if self.phase == Phase::Idle
            && let Some(h) = &mut self.link
        {
            h.turns.commit();
            // Older helpers ignore the extra line and still see the original acknowledgement.
            if let Some(at) = self.released.take() {
                self.send(&format!("submit-ms\t{}\ncommitted\n", at.elapsed().as_millis()));
            } else {
                self.send("committed\n");
            }
        }
    }

    fn consent(&self, turn: u64) -> Option<&Consent> {
        self.link.as_ref()?.turns.get(turn)
    }

    /// Never start a new helper for an edit. Only the original one can know this recording.
    pub fn feedback(&mut self, session: &mut Session, paths: &Paths) {
        self.forward(session.take_feedback(), session.take_reviews(), paths);
    }

    fn forward(&mut self, feedback: Vec<Feedback>, reviews: Vec<Review>, paths: &Paths) {
        if self.phase != Phase::Idle || self.link.is_none() || (feedback.is_empty() && reviews.is_empty()) {
            return;
        }
        let now = Consent::current(paths);
        for edit in feedback {
            if self.consent(edit.turn).is_some_and(|old| now.allows_learning(old))
                && let Some(message) = edit.message()
            {
                self.send(&message);
            }
        }
        for review in reviews {
            if self.consent(review.turn).is_some_and(|old| now.allows_edits(old))
                && let Some(message) = review.message()
            {
                self.send(&message);
            }
        }
    }

    fn discard_turn(&mut self) {
        self.released = None;
        if let Some(h) = &mut self.link {
            h.turns.cancel();
        }
    }

    pub fn stop(&mut self, cancel: bool) {
        if cancel {
            self.discard_turn();
        }
        if self.phase == Phase::Recording {
            self.released = (self.measure && !cancel).then(Instant::now);
            if !self.send(if cancel { "cancel\n" } else { "stop\n" }) {
                return;
            }
            self.phase = Phase::Finishing;
        }
        if cancel && self.phase == Phase::Finishing {
            // The helper owes exactly one terminal reply, even after a normal stop.
            self.ignore += 1;
            self.phase = Phase::Idle;
            self.text.clear();
        }
    }

    fn spawn(path: &Path, executable: Option<(u64, u64)>) -> std::io::Result<Helper> {
        let (ours, theirs) = UnixStream::pair()?;
        ours.set_nonblocking(true)?;
        let output = theirs.try_clone()?;
        let child = Command::new(path)
            .stdin(Stdio::from(OwnedFd::from(theirs)))
            .stdout(Stdio::from(OwnedFd::from(output)))
            .spawn()?;
        Ok(Helper { child, stream: ours, executable, turns: Turns::default() })
    }

    fn send(&mut self, line: &str) -> bool {
        // The standard library sends with MSG_NOSIGNAL, so a closed socket is just an error.
        let sent = self.link.as_mut().is_some_and(|h| h.stream.write_all(line.as_bytes()).is_ok());
        if !sent {
            self.close();
        }
        sent
    }

    fn close(&mut self) {
        self.released = None;
        self.measure = false;
        self.phase = Phase::Idle;
        self.ignore = 0;
        self.buffer.clear();
        if let Some(Helper { mut child, stream, .. }) = self.link.take() {
            drop(stream);
            // It ends when its input does. Waiting elsewhere keeps typing smooth.
            std::thread::spawn(move || child.wait());
        }
    }

    pub fn read(&mut self) -> u32 {
        // The frontend copies each event before asking for the next one.
        self.text.clear();
        loop {
            while let Some(end) = self.buffer.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buffer.drain(..=end).collect();
                let line = String::from_utf8_lossy(&line[..end]);
                let (kind, text) = line.split_once('\t').unwrap_or((&line, ""));
                let kind = match kind {
                    "partial" => PARTIAL,
                    "meter" => METER,
                    "final" => FINAL,
                    "error" => ERROR,
                    _ => continue,
                };
                let preview = matches!(kind, PARTIAL | METER);
                if self.ignore > 0 {
                    self.ignore -= usize::from(!preview);
                    continue;
                }
                if self.phase == Phase::Idle || (preview && self.phase != Phase::Recording) {
                    continue;
                }
                self.text = text.into();
                if !preview {
                    self.phase = Phase::Idle;
                    if kind != FINAL || text.is_empty() {
                        self.discard_turn();
                    }
                }
                return kind;
            }
            let Some(Helper { stream, .. }) = &mut self.link else { return NONE };
            let mut chunk = [0; 4096];
            match stream.read(&mut chunk) {
                Ok(n) if n > 0 => self.buffer.extend(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => return NONE,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                _ => {
                    self.close();
                    self.text.clear();
                    return CLOSED;
                }
            }
        }
    }
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_atomic_helper_upgrade_changes_the_file_identity() {
        let dir = std::env::temp_dir().join(format!("kotovox-helper-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("speech");
        let next = dir.join("replacement");
        std::fs::write(&path, "old").unwrap();
        let launched = identity(&path).unwrap();
        std::fs::write(&next, "new").unwrap();
        assert_eq!(identity(&path), Some(launched));
        std::fs::rename(&next, &path).unwrap();
        assert_ne!(identity(&path).unwrap(), launched);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_switch_cycle_blocks_only_its_own_messages_on_the_helper_socket() {
        use kotovox_core::{config::ENABLED, review};
        use std::fs;
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        let dir = std::env::temp_dir().join(format!("kotovox-wire-{}", std::process::id()));
        let paths = Paths { data: dir.clone(), config: dir.clone(), memory: dir.join("memory.tsv") };
        for path in [&dir, &paths.samples(), &paths.pronunciations()] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let replace = |path: &Path, bytes: &[u8]| {
            let tmp = dir.join("new");
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&tmp)
                .unwrap()
                .write_all(bytes)
                .unwrap();
            fs::rename(tmp, path).unwrap();
        };
        let learn = paths.pronunciations().join(ENABLED);
        let edits = paths.samples().join(review::ENABLED);
        replace(&learn, &1_u128.to_le_bytes());
        replace(&edits, &[]);
        replace(&paths.samples().join(ENABLED), &[]);
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let mut turns = Turns::default();
        let mut expected = String::new();
        for turn in 1..=3 {
            turns.begin(turn, Consent::current(&paths));
            turns.commit();
        }
        let child = Command::new("true").spawn().unwrap();
        let mut voice = Voice::default();
        voice.link = Some(Helper { child, stream, executable: None, turns });
        for turn in 1..=5 {
            let learn_msg = format!("correct\t{turn}\tblue dock\tBlueDoc");
            let edit_msg = format!("review\t{turn}\tsent\t0\tblue dock\tBlueDoc");
            match turn {
                1 => expected.push_str(&format!("{learn_msg}\n{edit_msg}\n")),
                2 => {
                    replace(&learn, &2_u128.to_le_bytes());
                    expected.push_str(&format!("{edit_msg}\n"));
                }
                3 => {
                    let turns = &mut voice.link.as_mut().unwrap().turns;
                    turns.begin(4, Consent::current(&paths));
                    turns.commit();
                    replace(&edits, &[]);
                }
                4 => expected.push_str(&format!("{learn_msg}\n")),
                _ => {} // No submission for this ID.
            }
            voice.forward(
                vec![Feedback::read(&learn_msg).unwrap()],
                vec![Review::read(&edit_msg).unwrap()],
                &paths,
            );
        }
        voice.close();
        let mut wire = String::new();
        peer.read_to_string(&mut wire).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(wire, expected);
    }

    #[test]
    fn commit_timing_belongs_to_one_opted_in_successful_release() {
        for (measure, cancel, result, timed) in [
            (false, false, "final\theard", false),
            (true, true, "final\theard", false),
            (true, false, "error\tbusy", false),
            (true, false, "final\t", false),
            (true, false, "final\theard", true),
        ] {
            let mut v = Voice::default();
            v.phase = Phase::Recording;
            v.measure = measure;
            let (ours, mut peer) = UnixStream::pair().unwrap();
            ours.set_nonblocking(true).unwrap();
            let child = Command::new("true").spawn().unwrap();
            let mut turns = Turns::default();
            turns.begin(7, Consent::default());
            v.link = Some(Helper { child, stream: ours, executable: None, turns });
            v.stop(false);
            if cancel {
                v.stop(true);
            }
            writeln!(peer, "{result}").unwrap();
            let response = v.read();
            if response == FINAL && !v.text().is_empty() {
                v.committed();
            }
            assert_eq!(v.consent(7).is_some(), !cancel && result == "final\theard");
            assert!(v.released.is_none());
            v.close();
            assert!(v.consent(7).is_none());
            let mut wire = String::new();
            peer.read_to_string(&mut wire).unwrap();
            assert_eq!(wire.contains("submit-ms\t"), timed);
            assert_eq!(wire.ends_with("committed\n"), !cancel && result == "final\theard");
            assert!(wire.starts_with("stop\n"));
        }
    }

    #[test]
    fn late_replies_never_finish_the_next_recording() {
        let mut v = Voice::default();
        v.phase = Phase::Finishing;
        v.stop(true);
        v.stop(true);
        assert_eq!(v.ignore, 1);
        v.phase = Phase::Recording;
        v.buffer.extend_from_slice(b"meter\t0.0s\npartial\told\nfinal\tstale\npartial\tnew\nfin");
        assert_eq!(v.read(), PARTIAL);
        assert_eq!(v.text(), "new");
        assert_eq!(v.read(), NONE);
        v.buffer.extend_from_slice(b"al\tcurrent\n");
        assert_eq!(v.read(), FINAL);
        assert_eq!(v.text(), "current");
        assert_eq!(v.phase, Phase::Idle);
        v.stop(true);
        assert_eq!(v.ignore, 0);
    }

    #[test]
    fn a_meter_never_finishes_a_recording() {
        let mut v = Voice::default();
        v.phase = Phase::Recording;
        v.buffer.extend_from_slice(b"meter\t1.2s\nmeter\t1.6s\nfinal\twords\n");
        assert_eq!(v.read(), METER);
        assert_eq!(v.phase, Phase::Recording);
        v.phase = Phase::Finishing;
        assert_eq!(v.read(), FINAL);
        assert_eq!(v.text(), "words");
    }

    #[test]
    fn errors_and_superseded_previews_are_drained_once() {
        let mut v = Voice::default();
        v.phase = Phase::Finishing;
        v.ignore = 1;
        v.buffer.extend_from_slice(b"error\tprevious\npartial\tlate\nfinal\taccepted\n");
        assert_eq!(v.read(), FINAL);
        assert_eq!(v.text(), "accepted");
        assert_eq!(v.read(), NONE);
        assert!(v.text().is_empty());
    }
}
