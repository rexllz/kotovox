//! The helper pins its own opt-in files. Check again here before any
//! correction crosses the socket, even if a switch went off and on again.

use kotovox_core::config::{ENABLED, Paths};
use kotovox_core::{review, storage};
use std::collections::VecDeque;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

// The input thread only needs metadata. The change time also catches an
// inode recycled between two requests. The helper checks its open handles
// or the learning epoch again before storing anything.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

fn marker(dir: &Path, name: &str, bytes: u64, uid: u32) -> Option<Stamp> {
    let parent = dir.symlink_metadata().ok()?;
    if !parent.is_dir() || !storage::private_to(&parent, uid) {
        return None;
    }
    let m = storage::private_marker(&dir.join(name), uid, bytes)?;
    Some(Stamp { device: m.dev(), inode: m.ino(), changed: (m.ctime(), m.ctime_nsec()) })
}

#[derive(Default)]
pub struct Consent {
    learn: Option<Stamp>,
    capture: Option<Stamp>,
    edits: Option<Stamp>,
}

impl Consent {
    pub fn current(paths: &Paths) -> Self {
        let Ok(owner) = fs::metadata("/proc/self") else { return Self::default() };
        let uid = owner.uid();
        let dir = paths.samples();
        let capture = marker(&dir, ENABLED, 0, uid);
        Self {
            learn: marker(&paths.pronunciations(), ENABLED, size_of::<u128>() as u64, uid),
            capture,
            edits: capture.and_then(|_| marker(&dir, review::ENABLED, 0, uid)),
        }
    }

    pub fn learn(&self) -> bool {
        self.learn.is_some()
    }

    pub fn capture(&self) -> bool {
        self.capture.is_some()
    }

    pub fn edits(&self) -> bool {
        self.edits.is_some()
    }

    pub fn allows_learning(&self, previous: &Self) -> bool {
        self.learn() && self.learn == previous.learn
    }

    pub fn allows_edits(&self, previous: &Self) -> bool {
        self.edits() && self.edits == previous.edits && self.capture == previous.capture
    }
}

// Only committed turns on this helper connection can receive feedback.
// Store no words, audio or field identifiers here.
#[derive(Default)]
pub(super) struct Turns {
    pending: Option<(u64, Consent)>,
    recent: VecDeque<(u64, Consent)>,
}

impl Turns {
    pub fn begin(&mut self, id: u64, consent: Consent) {
        self.pending = (id != 0).then_some((id, consent));
    }

    pub fn cancel(&mut self) {
        self.pending = None;
    }

    pub fn commit(&mut self) {
        if let Some(turn) = self.pending.take() {
            if self.recent.len() == review::TURNS {
                self.recent.pop_front();
            }
            self.recent.push_back(turn);
        }
    }

    pub fn get(&self, id: u64) -> Option<&Consent> {
        self.recent.iter().find(|(turn, _)| *turn == id).map(|(_, consent)| consent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};

    fn write(path: &Path, data: &[u8]) {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .unwrap()
            .write_all(data)
            .unwrap();
    }

    #[test]
    fn opt_ins_are_independent_and_belong_to_the_original_turn() {
        let dir = std::env::temp_dir().join(format!("kotovox-opt-in-{}", std::process::id()));
        let paths = Paths { data: dir.clone(), config: dir.clone(), memory: dir.join("memory.tsv") };
        for folder in [&dir, &paths.samples(), &paths.pronunciations()] {
            fs::DirBuilder::new().mode(0o700).create(folder).unwrap();
        }
        let current = || Consent::current(&paths);
        let samples = paths.samples().join(ENABLED);
        let edits = paths.samples().join(review::ENABLED);
        let learn = paths.pronunciations().join(ENABLED);
        let off = current();
        assert!(!off.capture() && !off.learn() && !off.edits());
        write(&edits, &[]);
        assert!(!current().edits());
        write(&samples, &[]);
        write(&learn, &[1; size_of::<u128>()]);
        let first = current();
        assert!(first.capture() && first.edits() && first.learn());
        assert!(!first.allows_learning(&off) && !first.allows_edits(&off));
        assert!(first.allows_learning(&current()) && first.allows_edits(&current()));

        let replace = |file: &Path, data: &[u8]| {
            let temp = dir.join("replacement");
            write(&temp, data);
            fs::rename(temp, file).unwrap();
        };
        replace(&learn, &[2; size_of::<u128>()]);
        assert!(!current().allows_learning(&first) && current().allows_edits(&first));
        let second = current();
        replace(&edits, &[]);
        assert!(current().allows_learning(&second) && !current().allows_edits(&second));
        let third = current();
        replace(&samples, &[]);
        assert!(!current().allows_edits(&third));

        replace(&learn, &[1]);
        assert!(!current().learn());
        fs::remove_file(&edits).unwrap();
        symlink(&samples, &edits).unwrap();
        assert!(!current().edits());
        fs::remove_file(&edits).unwrap();
        fs::hard_link(&samples, &edits).unwrap();
        assert!(!current().capture() && !current().edits());
        fs::remove_file(&edits).unwrap();
        write(&edits, &[]);
        fs::set_permissions(&edits, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(current().capture() && !current().edits());
        fs::set_permissions(paths.samples(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!current().capture());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_the_last_committed_turns_are_available_on_this_connection() {
        let mut turns = Turns::default();
        turns.begin(1, Consent::default());
        assert!(turns.get(1).is_none());
        turns.begin(0, Consent::default());
        turns.commit();
        assert!(turns.get(1).is_none() && turns.get(0).is_none());
        let end = 2 + review::TURNS as u64;
        for id in 2..=end {
            turns.begin(id, Consent::default());
            turns.commit();
            turns.commit();
        }
        assert!(turns.get(2).is_none() && turns.get(3).is_some() && turns.get(end).is_some());
        assert!(Turns::default().get(end).is_none());
    }
}
