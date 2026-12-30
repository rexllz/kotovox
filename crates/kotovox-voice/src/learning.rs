//! Local, opt-in pronunciation templates. The replay archive is never opened here.
use crate::Paths;
use kotovox_core::dictation::Feedback;
use kotovox_core::{config::ENABLED, storage};
use kotovox_speech::pronunciation::{SIZE, Template, Trace};
use kotovox_speech::recording::Recording;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DATA: &str = "profiles";
// The directory lock permits one writer. A fixed name lets clear remove a crashed write.
const PENDING: &str = ".pending";
/// Bump when changing the frozen encoder or the feature representation.
const FORMAT: &[u8; 4] = b"KVP1";
/// Up to 64 active corrections, below 100 KiB on disk.
const CAPACITY: usize = 64;
type Key = [u8; 32];
const ENTRY: usize = 32 + 1 + 2 + SIZE;
const MAX_BYTES: usize = FORMAT.len() + CAPACITY * ENTRY;

/// Bind the features to a specific pair without storing the spellings twice.
/// This is an index, not protection against guessing a known word.
fn key(heard: &str, meant: &str) -> Key {
    let mut h = Sha256::new();
    h.update(heard.to_lowercase());
    h.update([0]);
    h.update(meant.to_lowercase());
    h.finalize().into()
}

#[derive(Default)]
struct Profiles(Vec<(Key, Template)>);

impl Profiles {
    fn read(dir: &Path) -> io::Result<Self> {
        let Some(data) = private_file(&dir.join(DATA), MAX_BYTES)? else {
            return Ok(Self::default());
        };
        let bad = || io::Error::other("unrecognized pronunciation file");
        let entries = data.strip_prefix(FORMAT).ok_or_else(bad)?;
        if !entries.len().is_multiple_of(ENTRY) {
            return Err(bad());
        }
        let mut list = Vec::new();
        for row in entries.chunks_exact(ENTRY) {
            let k = row[..32].try_into().map_err(|_| bad())?;
            let frames = usize::from(row[32]);
            let count = u16::from_le_bytes([row[33], row[34]]);
            let vector = row[35..].iter().map(|&x| x as i8).collect();
            let template = Template::from_parts(frames, vector, count).ok_or_else(bad)?;
            list.push((k, template));
        }
        Ok(Self(list))
    }

    fn observe(&mut self, k: Key, example: Template) -> bool {
        let model = if let Some(at) = self.0.iter().position(|(id, _)| id == &k) {
            if !self.0[at].1.observe(&example) {
                return false;
            }
            self.0.remove(at).1
        } else {
            example
        };
        if self.0.len() == CAPACITY {
            self.0.remove(0);
        }
        self.0.push((k, model));
        true
    }

    fn save(&self, dir: &Path) -> io::Result<()> {
        let mut data = FORMAT.to_vec();
        for (k, template) in &self.0 {
            let (frames, features, n) = template.parts();
            data.extend(k);
            data.push(frames as u8);
            data.extend_from_slice(&n.to_le_bytes());
            data.extend(features.iter().map(|&x| x as u8));
        }
        publish(dir, DATA, &data)
    }

    fn find(&self, heard: &str, meant: &str) -> Option<Template> {
        let k = key(heard, meant);
        self.0.iter().find(|(id, _)| id == &k).map(|(_, t)| t.clone())
    }
}

fn check_private(m: &fs::Metadata) -> io::Result<()> {
    if !storage::private_to(m, fs::metadata("/proc/self")?.uid()) {
        return Err(io::Error::other("pronunciation data must be private to the current user"));
    }
    Ok(())
}

fn open_dir(dir: &Path) -> io::Result<File> {
    let m = fs::symlink_metadata(dir)?;
    if !m.is_dir() {
        return Err(io::Error::other("expected a private pronunciation directory"));
    }
    check_private(&m)?;
    File::open(dir)
}

fn private_file(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !m.is_file() || m.nlink() != 1 || m.len() > limit as u64 {
        return Err(io::Error::other("invalid pronunciation data"));
    }
    check_private(&m)?;
    Ok(Some(fs::read(path)?))
}

fn publish(dir: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let temp = dir.join(PENDING);
    unlink(&temp)?;
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
    let result =
        f.write_all(data).and_then(|_| f.sync_data()).and_then(|()| fs::rename(&temp, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn epoch(dir: &Path) -> io::Result<Option<u128>> {
    private_file(&dir.join(ENABLED), size_of::<u128>())?
        .map(|v| {
            v.try_into().map(u128::from_le_bytes).map_err(|_| io::Error::other("invalid learning switch"))
        })
        .transpose()
}

/// Inspect the opt-in without opening the profiles or waiting on a writer.
pub fn setting(dir: &Path) -> Option<bool> {
    match open_dir(dir) {
        Ok(_) => epoch(dir).ok().map(|active| active.is_some()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
        Err(_) => None,
    }
}

fn unlink(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn manage(dir: &Path, action: &str) -> io::Result<String> {
    if !matches!(action, "on" | "off" | "status" | "clear") {
        return Err(io::Error::other("expected on, off, status or clear"));
    }
    if action == "on" {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    } else if !dir.try_exists()? {
        return Ok("off  0 profiles  0 observations".into());
    }
    let lock = open_dir(dir)?;
    lock.lock()?;
    if matches!(action, "off" | "clear") {
        unlink(&dir.join(ENABLED))?;
    }
    if action == "clear" {
        unlink(&dir.join(DATA))?;
    }
    if matches!(action, "off" | "clear") {
        unlink(&dir.join(PENDING))?;
        lock.sync_all()?;
    }
    let profiles = Profiles::read(dir)?;
    let enabled = epoch(dir)?.is_some();
    if action == "on" && !enabled {
        let id = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        publish(dir, ENABLED, &id.to_le_bytes())?;
        lock.sync_all()?;
    }
    let state = if enabled || action == "on" { "on" } else { "off" };
    let observations: usize = profiles.0.iter().map(|(_, t)| usize::from(t.parts().2)).sum();
    Ok(format!("{state}  {} profiles  {observations} observations", profiles.0.len()))
}

pub fn command(action: &str) -> io::Result<()> {
    let status = manage(&Paths::from_env().pronunciations(), action)?;
    writeln!(io::stdout(), "{status}")
}

/// Per-recording diagnostics. Only the scorer knows which pair was edited.
pub struct Coverage {
    saved: Vec<Key>,
    requested: Vec<Key>,
}

impl Coverage {
    #[cfg(test)]
    pub(crate) fn example(requested: (&str, &str), saved: (&str, &str)) -> Self {
        Self { requested: vec![key(requested.0, requested.1)], saved: vec![key(saved.0, saved.1)] }
    }

    pub fn requested_and_saved(&self, heard: &str, meant: &str) -> (bool, bool) {
        let k = key(heard, meant);
        (self.requested.contains(&k), self.saved.contains(&k))
    }
}

/// Match for one explicit offline comparison. Never create a turn, enrollment
/// or switch. Recheck consent on each clip in case the user paused learning.
pub fn replay(dir: &Path, recording: &mut Recording) -> io::Result<Coverage> {
    let disabled = || io::Error::other("pronunciation matching is off");
    if !dir.try_exists()? {
        return Err(disabled());
    }
    let lock = open_dir(dir)?;
    lock.try_lock_shared()?;
    epoch(dir)?.ok_or_else(disabled)?;
    let profiles = Profiles::read(dir)?;
    let mut requested = Vec::new();
    recording.personalize(|heard, meant| {
        requested.push(key(heard, meant));
        profiles.find(heard, meant)
    });
    Ok(Coverage { saved: profiles.0.into_iter().map(|(k, _)| k).collect(), requested })
}

/// One in-flight request. Its trace is usable only after the matching commit acknowledgement.
pub struct Turn {
    id: u64,
    epoch: u128,
    profiles: Profiles,
    trace: Option<Trace>,
}

impl Turn {
    pub fn prepare(&mut self, recording: &mut Recording) {
        recording.personalize(|heard, meant| self.profiles.find(heard, meant));
        self.profiles = Profiles::default();
    }

    pub fn finish(&mut self, recording: &mut Recording, submitted: &str) {
        self.trace = recording.take_trace(submitted);
    }
}

struct Committed {
    id: u64,
    at: Instant,
    trace: Trace,
    used: Vec<Key>,
}

/// This history is local to one helper connection, including across rapid consecutive turns.
pub struct History {
    dir: PathBuf,
    epoch: Option<u128>,
    recent: VecDeque<Committed>,
}

impl History {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, epoch: None, recent: VecDeque::new() }
    }

    fn expire(&mut self, active: Option<u128>) {
        if self.epoch != active {
            self.recent.clear();
            self.epoch = active;
        }
        self.recent.retain(|t| t.at.elapsed() < Duration::from_secs(300));
    }

    pub fn begin(&mut self, id: u64) -> Option<Turn> {
        if id == 0 {
            self.expire(None);
            return None;
        }
        let lock = open_dir(&self.dir).ok()?;
        lock.try_lock_shared().ok()?;
        self.expire(epoch(&self.dir).ok().flatten());
        Some(Turn { id, epoch: self.epoch?, profiles: Profiles::read(&self.dir).ok()?, trace: None })
    }

    pub fn commit(&mut self, turn: Turn) {
        let Some(trace) = turn.trace else {
            return;
        };
        if self.epoch != Some(turn.epoch) {
            return;
        }
        self.recent.retain(|t| t.id != turn.id);
        if self.recent.len() == 8 {
            self.recent.pop_front();
        }
        self.recent.push_back(Committed { id: turn.id, at: Instant::now(), trace, used: Vec::new() });
    }

    pub fn learn(&mut self, edit: Feedback) -> io::Result<bool> {
        if self.recent.is_empty() {
            return Ok(false);
        }
        // Never hold up a new recording waiting for another process to update the switch.
        let lock = open_dir(&self.dir)?;
        if lock.try_lock().is_err() {
            return Ok(false);
        }
        self.expire(epoch(&self.dir)?);
        let Some(turn) = self.recent.iter_mut().find(|t| t.id == edit.turn) else {
            return Ok(false);
        };
        let k = key(&edit.heard, &edit.meant);
        if turn.used.contains(&k) || turn.used.len() >= 8 {
            return Ok(false);
        }
        let Some(example) = turn.trace.example_at(&edit.heard, edit.offset) else {
            return Ok(false);
        };
        let mut profiles = Profiles::read(&self.dir)?;
        if !profiles.observe(k, example) {
            return Ok(false);
        }
        profiles.save(&self.dir)?;
        turn.used.push(k);
        Ok(true)
    }
}

#[cfg(test)]
mod practice;

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn replay_can_only_read_enabled_profiles_and_never_enrolls() {
        use kotovox_core::sound::Readings;
        use kotovox_speech::names::{Name, Names};

        let home = crate::support::Home::new();
        let d = home.0.join("profile");
        let recording = || {
            let mut name = Name::new("RainDart");
            name.heard.push("rain dock".into());
            Recording::new(String::new(), Names::new([name], &Readings::default()))
        };
        assert!(replay(&d, &mut recording()).is_err());
        assert!(!d.exists());
        manage(&d, "on").unwrap();
        let check = |r: &mut Recording| replay(&d, r).unwrap().requested_and_saved("rain dock", "RainDart");
        assert_eq!(check(&mut recording()), (true, false));
        let mut profiles = Profiles::default();
        let example = Template::from_parts(9, vec![1; SIZE], 1).unwrap();
        assert!(profiles.observe(key("rain dock", "RainDart"), example));
        profiles.save(&d).unwrap();
        let before = fs::read(d.join(DATA)).unwrap();
        assert_eq!(check(&mut recording()), (true, true));
        let unrelated = replay(&d, &mut recording()).unwrap();
        assert_eq!(unrelated.requested_and_saved("rain dock", "RainDesk"), (false, false));
        assert_eq!(check(&mut Recording::new(String::new(), Names::default())), (false, true));
        manage(&d, "off").unwrap();
        assert!(replay(&d, &mut recording()).is_err());
        assert_eq!(fs::read(d.join(DATA)).unwrap(), before);
    }

    #[test]
    fn a_committed_edit_survives_restart_and_is_counted_once() {
        use kotovox_speech::names::Names;
        use kotovox_speech::transducer::{STEP, Sounds};
        use kotovox_speech::{Ears, Error, Heard};

        // Provide aligned encoder output without a microphone, downloaded weights or real speech.
        struct Script;
        impl Ears for Script {
            fn hear(&mut self, _: &[f32], _: &str, names: &mut Names) -> Result<Heard, Error> {
                let width = SIZE / 3;
                let mut features = vec![0.0; 18 * width];
                features[..9 * width].fill(1.0);
                names.observe_encoder(&Sounds::new(features, width));
                Ok(Heard { text: "rain dock.".into(), pieces: vec![(0, 0), (5, 5 * STEP), (9, 9 * STEP)] })
            }
        }

        let home = crate::support::Home::new();
        let d = home.0.join("profile");
        manage(&d, "on").unwrap();
        let correction = |id| {
            let edit =
                Feedback { turn: id, heard: "rain dock".into(), meant: "RainDart".into(), offset: None };
            Feedback::read(edit.message().unwrap().trim_end()).unwrap()
        };
        let mut h = History::new(d.clone());
        let prepare = |h: &mut History, id, rewrite| {
            let mut t = h.begin(id).unwrap();
            let mut recording = Recording::new(String::new(), Names::default());
            t.prepare(&mut recording);
            let input = [0.2, -0.2].repeat(9 * STEP);
            let text = recording.text(&input, &mut Script).unwrap();
            t.finish(&mut recording, if rewrite { "other" } else { &text });
            t
        };
        let pending = prepare(&mut h, 1, false);
        assert!(!h.learn(correction(1)).unwrap());
        h.commit(pending);
        assert!(!h.learn(correction(2)).unwrap());
        let mut wrong_offset = correction(1);
        wrong_offset.offset = Some(1);
        assert!(!h.learn(wrong_offset).unwrap());
        assert!(h.learn(correction(1)).unwrap());
        assert!(!h.learn(correction(1)).unwrap());
        let rewritten = prepare(&mut h, 2, true);
        h.commit(rewritten);
        assert!(!h.learn(correction(2)).unwrap());
        assert_eq!(manage(&d, "status").unwrap(), "on  1 profiles  1 observations");
        drop(h);

        let mut restarted = History::new(d.clone());
        assert!(!restarted.learn(correction(1)).unwrap());
        let t = restarted.begin(3).unwrap();
        assert_eq!(t.profiles.find("rain dock", "RainDart").unwrap().parts().0, 9);
        let next = prepare(&mut restarted, 4, false);
        restarted.commit(next);
        assert!(restarted.learn(correction(4)).unwrap());
        assert_eq!(manage(&d, "status").unwrap(), "on  1 profiles  2 observations");
    }

    #[test]
    fn unfinished_expired_and_revoked_turns_cannot_write() {
        let home = crate::support::Home::new();
        let d = home.0.join("profile");
        manage(&d, "on").unwrap();
        let mut h = History::new(d.clone());
        let correction =
            |turn| Feedback { turn, heard: "rain dock".into(), meant: "RainDart".into(), offset: None };
        for id in 1..=10 {
            let mut t = h.begin(id).unwrap();
            t.trace = Some(Trace::default());
            h.commit(t);
        }
        assert_eq!(h.recent.len(), 8);
        assert!(!h.learn(correction(1)).unwrap());
        h.recent.front_mut().unwrap().at -= Duration::from_secs(301);
        assert!(!h.learn(correction(3)).unwrap());
        assert_eq!(h.recent.len(), 7);
        let mut pending = h.begin(11).unwrap();
        pending.trace = Some(Trace::default());
        manage(&d, "clear").unwrap();
        manage(&d, "on").unwrap();
        h.commit(pending);
        assert!(!h.learn(correction(11)).unwrap());
        assert!(h.recent.is_empty());
        assert!(!d.join(DATA).exists());
    }

    #[test]
    fn a_linked_opt_in_or_profile_is_not_private() {
        let home = crate::support::Home::new();
        let d = home.0.join("profile");
        manage(&d, "on").unwrap();
        let other = home.0.join("copy");
        fs::hard_link(d.join(ENABLED), &other).unwrap();
        assert_eq!(setting(&d), None);
        assert!(History::new(d.clone()).begin(1).is_none());
        fs::remove_file(&other).unwrap();
        assert_eq!(setting(&d), Some(true));
        Profiles::default().save(&d).unwrap();
        fs::hard_link(d.join(DATA), &other).unwrap();
        assert!(Profiles::read(&d).is_err());
        manage(&d, "clear").unwrap();
        assert!(other.is_file());
    }

    #[test]
    fn explicit_consent_survives_restarts_and_clear_disables_use() {
        let home = crate::support::Home::new();
        let d = home.0.join("profile");
        let mut h = History::new(d.clone());
        assert!(manage(&d, "status").unwrap().starts_with("off"));
        assert!(!d.exists());
        assert!(h.begin(1).is_none());
        assert!(manage(&d, "on").unwrap().starts_with("on"));
        assert!(h.begin(0).is_none());
        let turn = h.begin(1).unwrap();
        let old = turn.epoch;
        h.commit(turn);
        assert!(h.recent.is_empty());
        let mut profiles = Profiles::default();
        let example = Template::from_parts(14, vec![5; SIZE], 1).unwrap();
        profiles.observe(key("River Leap", "RiverLeaf"), example.clone());
        profiles.observe(key("river leap", "RiverLeaf"), example);
        profiles.save(&d).unwrap();
        assert_eq!(manage(&d, "status").unwrap(), "on  1 profiles  2 observations");
        for file in [ENABLED, DATA] {
            assert_eq!(fs::metadata(d.join(file)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        let data = fs::read(d.join(DATA)).unwrap();
        assert!(!data.windows(5).any(|b| b == b"River"));
        manage(&d, "off").unwrap();
        assert!(h.begin(2).is_none());
        manage(&d, "on").unwrap();
        let mut restarted = History::new(d.clone());
        let t = restarted.begin(3).unwrap();
        assert_ne!(old, t.epoch);
        assert_eq!(t.profiles.find("River Leap", "RiverLeaf").unwrap().parts().2, 2);
        assert!(t.profiles.find("other", "RiverLeaf").is_none());
        fs::write(d.join(PENDING), b"interrupted").unwrap();
        assert_eq!(manage(&d, "clear").unwrap(), "off  0 profiles  0 observations");
        assert!(!d.join(DATA).exists());
        assert!(!d.join(PENDING).exists());
        assert!(restarted.begin(4).is_none());
    }

    #[test]
    fn bounded_eviction_and_malformed_files_cannot_block_dictation() {
        let home = crate::support::Home::new();
        let d = home.0.join("profile");
        manage(&d, "on").unwrap();
        let mut profiles = Profiles::default();
        let example = Template::from_parts(12, vec![7; SIZE], 1).unwrap();
        for n in 0..=CAPACITY {
            profiles.observe(key(&n.to_string(), "demo"), example.clone());
        }
        profiles.save(&d).unwrap();
        let profiles = Profiles::read(&d).unwrap();
        assert_eq!(profiles.0.len(), CAPACITY);
        assert!(profiles.find("0", "demo").is_none());
        assert!(profiles.find("1", "demo").is_some());
        assert_eq!(fs::metadata(d.join(DATA)).unwrap().len() as usize, MAX_BYTES);
        let mut h = History::new(d.clone());
        for invalid in [vec![], b"KVP0".to_vec(), b"KVP1bad".to_vec(), vec![0; MAX_BYTES + 1]] {
            fs::write(d.join(DATA), invalid).unwrap();
            assert!(h.begin(2).is_none());
        }
        fs::remove_file(d.join(DATA)).unwrap();
        symlink(d.join(ENABLED), d.join(DATA)).unwrap();
        assert!(h.begin(2).is_none());
        manage(&d, "clear").unwrap();
        fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(manage(&d, "on").is_err());
    }
}
