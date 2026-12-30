//! Opt-in, local replay fixtures. Later substitutions require a separate opt-in.
pub mod edits;
mod timing;
use crate::{Paths, RATE};
use kotovox_core::{config::ENABLED, review, storage};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const LIMIT: u64 = 256 * 1024 * 1024;
// Keep the optional in-memory copy bounded even with a stuck key.
const MAX_FRAMES: usize = RATE as usize * 600;

fn root() -> PathBuf {
    Paths::from_env().samples()
}

fn owned(m: &fs::Metadata) -> bool {
    fs::metadata("/proc/self").is_ok_and(|me| storage::private_to(m, me.uid()))
}

fn private(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|m| m.is_dir() && owned(&m))
}

fn marker(path: &Path) -> Option<fs::Metadata> {
    storage::private_marker(path, fs::metadata("/proc/self").ok()?.uid(), 0)
}

fn active(path: &Path) -> bool {
    private(path) && marker(&path.join(ENABLED)).is_some()
}

fn same(old: &File, now: fs::Metadata) -> bool {
    old.metadata().is_ok_and(|m| (m.dev(), m.ino()) == (now.dev(), now.ino()))
}

// Pin each empty marker by its open file. Unlinking and immediately enabling
// again cannot restore consent for a recording that was already in progress.
pub struct Consent {
    capture: File,
    edits: Option<File>,
}

impl Consent {
    pub fn current() -> Option<Self> {
        Self::at(&root())
    }

    fn at(path: &Path) -> Option<Self> {
        if !private(path) {
            return None;
        }
        let open = |name: &str| {
            let p = path.join(name);
            let m = marker(&p)?;
            let f = File::open(p).ok()?;
            same(&f, m).then_some(f)
        };
        Some(Self { capture: open(ENABLED)?, edits: open(review::ENABLED) })
    }

    fn active(&self, path: &Path) -> bool {
        private(path) && marker(&path.join(ENABLED)).is_some_and(|m| same(&self.capture, m))
    }

    fn reviewable(&self, path: &Path) -> bool {
        self.active(path)
            && self
                .edits
                .as_ref()
                .is_some_and(|f| marker(&path.join(review::ENABLED)).is_some_and(|m| same(f, m)))
    }
}

/// Check only the opt-ins. A missing marker is off, a malformed one is unknown.
pub fn settings(path: &Path) -> (Option<bool>, Option<bool>) {
    let missing = |p: &Path| p.symlink_metadata().is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    let off = (Some(false), Some(false));
    if missing(path) {
        return off;
    }
    if !private(path) {
        return (None, None);
    }
    let Some(consent) = Consent::at(path) else {
        return if missing(&path.join(ENABLED)) { off } else { (None, None) };
    };
    let edits = consent.edits.is_some();
    (Some(true), (edits || missing(&path.join(review::ENABLED))).then_some(edits))
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = create(path)?;
    f.write_all(bytes).inspect_err(|_| {
        let _ = fs::remove_file(path);
    })
}

fn create(path: &Path) -> io::Result<File> {
    OpenOptions::new().create_new(true).write(true).mode(0o600).open(path)
}

fn usage(path: &Path, nested: bool) -> io::Result<u64> {
    let mut size = 0u64;
    for item in fs::read_dir(path)? {
        let child = item?.path();
        let m = child.symlink_metadata()?;
        let bytes = if m.is_file() {
            m.len()
        } else if m.is_dir() && !nested {
            usage(&child, true)?
        } else {
            return Err(io::Error::other("unexpected sample entry"));
        };
        size = size.saturating_add(bytes);
    }
    Ok(size)
}

/// Explicitly enabling creates a private marker. Disabling preserves existing clips.
pub fn command(action: &str) -> io::Result<()> {
    if action == "timing" {
        let summary = timing::report(&root())?;
        return writeln!(io::stdout(), "{summary}");
    }
    manage(&root(), action)
}

fn manage(path: &Path, action: &str) -> io::Result<()> {
    if action == "on" {
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    } else if !matches!(action, "off" | "status") {
        return Err(io::Error::other("expected on, off, status or timing"));
    } else if !path.try_exists()? {
        println!("off");
        return Ok(());
    }
    if !private(path) {
        return Err(io::Error::other("expected private sample directory"));
    }
    let dir = File::open(path)?;
    dir.lock()?;
    let marker = path.join(ENABLED);
    match action {
        "on" if !active(path) => {
            // A crash between the two unlinks below can leave an edit
            // marker without its recording. Never adopt it for a new opt-in.
            let edits = path.join(review::ENABLED);
            edits::disable(path)?;
            match edits.symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
                Ok(_) => return Err(io::Error::other("invalid edit switch")),
            }
            write(&marker, &[])?;
        }
        "off" => {
            if active(path) {
                fs::remove_file(marker)?;
            }
            edits::disable(path)?;
        }
        _ => {}
    }
    let state = if active(path) { "on" } else { "off" };
    println!("{state}  {} / {LIMIT} bytes  {}", usage(path, false)?, path.display());
    Ok(())
}

#[derive(Default)]
pub struct Clip {
    pcm: Vec<u8>,
    overflow: bool,
    pub timing: String,
    pub raw: String,
    pub submitted: String,
}

impl Clip {
    /// Keep only new frames, including the tail used for the final result.
    pub fn append(&mut self, frames: &[f32]) {
        if self.overflow {
            return;
        }
        if self.pcm.len() / 2 + frames.len() > MAX_FRAMES {
            self.overflow = true;
            self.pcm = Vec::new();
            return;
        }
        self.pcm.extend(frames.iter().flat_map(|f| ((f * 32768.).round() as i16).to_le_bytes()));
    }

    fn store(&self, path: &Path, limit: u64, consent: &Consent) -> io::Result<Option<PathBuf>> {
        if self.overflow || self.pcm.is_empty() || self.submitted.is_empty() || !consent.active(path) {
            return Ok(None);
        }
        let dir = File::open(path)?;
        if dir.try_lock().is_err() || !consent.active(path) {
            return Ok(None);
        }
        let bytes = 44 + self.pcm.len() + self.raw.len() + self.submitted.len() + self.timing.len();
        if usage(path, false)?.saturating_add(bytes as u64) > limit {
            return Ok(None);
        }
        let id =
            SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        let tmp = path.join(format!(".partial-{id}"));
        DirBuilder::new().mode(0o700).create(&tmp)?;
        let folder = path.join(id.to_string());
        let result = (|| {
            let n = self.pcm.len() as u32;
            let mut wav = Vec::with_capacity(44);
            wav.extend(b"RIFF");
            wav.extend((36 + n).to_le_bytes());
            wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
            wav.extend(RATE.to_le_bytes());
            wav.extend((RATE * 2).to_le_bytes());
            wav.extend(b"\x02\0\x10\0data");
            wav.extend(n.to_le_bytes());
            if !self.timing.is_empty() {
                write(&tmp.join("timing.json"), self.timing.as_bytes())?;
            }
            let mut audio = create(&tmp.join("audio.wav"))?;
            audio.write_all(&wav)?;
            audio.write_all(&self.pcm)?;
            write(&tmp.join("raw.txt"), self.raw.as_bytes())?;
            write(&tmp.join("final.txt"), self.submitted.as_bytes())?;
            fs::rename(&tmp, &folder)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(tmp);
        }
        result.map(|_| Some(folder))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restarting_samples_never_restores_an_interrupted_edit_opt_in() {
        let home = crate::support::Home::new();
        let dir = home.0.join("archive");
        let capture = dir.join(ENABLED);
        let edits = dir.join(review::ENABLED);
        manage(&dir, "on").unwrap();
        write(&edits, &[]).unwrap();
        let original = Consent::at(&dir).unwrap();
        // An idempotent command keeps both existing decisions.
        manage(&dir, "on").unwrap();
        assert!(original.reviewable(&dir));
        // Simulate an interruption between the two unlinks in --samples off.
        fs::remove_file(&capture).unwrap();
        assert_eq!(settings(&dir), (Some(false), Some(false)));
        manage(&dir, "on").unwrap();
        assert_eq!(settings(&dir), (Some(true), Some(false)));
        assert!(!original.active(&dir));
        assert!(!Consent::at(&dir).unwrap().reviewable(&dir));
        assert!(!edits.try_exists().unwrap());
        write(&edits, &[]).unwrap();
        assert!(Consent::at(&dir).unwrap().reviewable(&dir));
    }

    #[test]
    fn an_unrecognized_edit_marker_cannot_be_adopted_or_removed() {
        let home = crate::support::Home::new();
        let dir = home.0.join("archive");
        manage(&dir, "on").unwrap();
        manage(&dir, "off").unwrap();
        let edits = dir.join(review::ENABLED);
        let other = home.0.join("other");
        write(&other, &[]).unwrap();
        std::os::unix::fs::symlink(&other, &edits).unwrap();
        assert!(manage(&dir, "on").is_err());
        assert!(edits.is_symlink() && other.is_file());
        assert!(Consent::at(&dir).is_none());
    }

    #[test]
    fn opt_in_cap_round_trip_and_revocation() {
        let path = std::env::temp_dir().join(format!("kv-test-samples-{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        let clip = || {
            let mut c = Clip { raw: "abc".into(), submitted: "ab".into(), ..Clip::default() };
            c.append(&[0.25]);
            c.append(&[-0.5]);
            c
        };
        assert!(Consent::at(&path).is_none());
        assert_eq!(usage(&path, false).unwrap(), 0);
        manage(&path, "on").unwrap();
        let first = Consent::at(&path).unwrap();
        clip().store(&path, 52, &first).unwrap();
        assert_eq!(usage(&path, false).unwrap(), 0);
        clip().store(&path, 53, &first).unwrap();
        clip().store(&path, 53, &first).unwrap();
        manage(&path, "off").unwrap();
        clip().store(&path, LIMIT, &first).unwrap();
        assert_eq!(usage(&path, false).unwrap(), 53);
        let entry = fs::read_dir(&path).unwrap().next().unwrap().unwrap().path();
        assert!(private(&entry));
        assert_eq!(crate::audio::read_wav(&entry.join("audio.wav")).unwrap(), [0.25, -0.5]);
        assert_eq!(fs::read(entry.join("raw.txt")).unwrap(), b"abc");
        assert_eq!(fs::read(entry.join("final.txt")).unwrap(), b"ab");
        for item in fs::read_dir(entry).unwrap() {
            assert_eq!(item.unwrap().metadata().unwrap().mode() & 0o777, 0o600);
        }
        manage(&path, "on").unwrap();
        assert!(clip().store(&path, LIMIT, &first).unwrap().is_none());
        let second = Consent::at(&path).unwrap();
        let mut timed = clip();
        timed.timing = "{}".into();
        timed.store(&path, 107, &second).unwrap();
        assert_eq!(usage(&path, false).unwrap(), 53);
        let mut timed = clip();
        timed.timing = "{}".into();
        timed.store(&path, 108, &second).unwrap();
        assert_eq!(usage(&path, false).unwrap(), 108);
        fs::remove_dir_all(path).unwrap();
    }
}
