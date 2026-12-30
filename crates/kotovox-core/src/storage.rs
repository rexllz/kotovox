//! Replace local files without truncating a live mapping or following an old temporary link.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Whether file permissions exclude other users and the owner is the expected user.
#[cfg(unix)]
pub fn private_to(m: &fs::Metadata, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    m.uid() == uid && m.mode() & 0o077 == 0
}

/// Inspect an opt-in file without following links or opening its contents.
#[cfg(unix)]
pub fn private_marker(path: &Path, uid: u32, bytes: u64) -> Option<fs::Metadata> {
    use std::os::unix::fs::MetadataExt;
    path.symlink_metadata()
        .ok()
        .filter(|m| m.is_file() && m.len() == bytes && m.nlink() == 1 && private_to(m, uid))
}

/// Write a private file beside its destination, then publish it with one rename.
pub fn replace(path: &Path, write: impl FnOnce(&mut BufWriter<File>) -> io::Result<()>) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let (temporary, file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let temporary = path.with_file_name(format!(".kotovox-{}-{id}.tmp", std::process::id()));
        if temporary == path {
            continue;
        }
        match options.open(&temporary) {
            Ok(file) => break (temporary, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        let mut out = BufWriter::new(file);
        write(&mut out)?;
        out.flush()?;
        out.get_ref().sync_all()?;
        drop(out);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_replacement_leaves_original_and_unrelated_files_intact() {
        let dir = crate::tests::workdir();
        let path = dir.join("model.tmp");
        fs::write(&path, "original").unwrap();
        let result = replace(&path, |out| {
            out.write_all(b"partial")?;
            Err(io::Error::other("interrupted"))
        });
        assert!(result.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        replace(&path, |out| out.write_all(b"complete")).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "complete");
        fs::remove_dir_all(dir).unwrap();
    }
}
