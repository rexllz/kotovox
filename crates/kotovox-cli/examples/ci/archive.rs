//! Compare a freshly extracted source release with the local commit.
//! Do not print unexpected names or run anything from the extracted tree.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::Check;

fn git(args: &[&str]) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let output =
        Command::new("git").arg("--no-replace-objects").env("GIT_NO_LAZY_FETCH", "1").args(args).output()?;
    if !output.status.success() {
        return Err("cannot read the local Git objects".into());
    }
    Ok(output.stdout)
}

pub(super) fn verify(root: &Path) -> Check {
    let id = git(&["rev-parse", "--verify", "HEAD"])?;
    let id = std::str::from_utf8(&id)?.trim();
    let entries = git(&["ls-tree", "-rz", "--full-tree", id])?;
    let tree = std::str::from_utf8(&entries)?;
    check_tree(root, id, tree, |oid| git(&["cat-file", "blob", oid]))?;
    println!("Source archive matches {id}.");
    Ok(())
}

fn check_tree(
    root: &Path,
    id: &str,
    tree: &str,
    blob: impl Fn(&str) -> Result<Vec<u8>, Box<dyn std::error::Error>>,
) -> Check {
    if !root.symlink_metadata()?.is_dir() {
        return Err("expected an extracted source directory".into());
    }
    let mut files = HashMap::new();
    let mut dirs = HashSet::new();
    for record in tree.split_terminator('\0') {
        let (info, name) = record.split_once('\t').ok_or("invalid Git tree entry")?;
        let (mode, oid) = info.split_once(" blob ").ok_or("unexpected Git object type")?;
        let executable = match mode {
            "100644" => false,
            "100755" => true,
            _ => return Err("only regular files belong in this release".into()),
        };
        let path = Path::new(name);
        dirs.extend(path.ancestors().skip(1));
        files.insert(path, (oid, executable));
    }
    let marker = Path::new(".cargo/config.toml");
    if !files.contains_key(marker) {
        return Err("missing archive revision marker in Git".into());
    }
    let mut todo = vec![PathBuf::new()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(root.join(&dir))? {
            let entry = entry?;
            let path = dir.join(entry.file_name());
            let meta = entry.metadata()?;
            if meta.is_dir() && dirs.contains(path.as_path()) {
                todo.push(path);
                continue;
            }
            let (oid, executable) = files.remove(path.as_path()).ok_or("unexpected item in archive")?;
            // Check file type before reading. A FIFO could block the check.
            if !meta.is_file() || meta.nlink() != 1 {
                return Err("expected an ordinary file without links".into());
            }
            if meta.mode() & 0o7000 != 0
                || (meta.mode() & 0o111 != 0) != executable
                || executable && meta.mode() & 0o100 == 0
            {
                return Err("unexpected file permissions in archive".into());
            }
            let mut expected = blob(oid)?;
            if path == marker {
                // This one tracked file uses export-subst in .gitattributes.
                let config = std::str::from_utf8(&expected)?;
                if config.matches("$Format:%H$").count() != 1 {
                    return Err("unexpected archive revision marker in Git".into());
                }
                expected = config.replace("$Format:%H$", id).into_bytes();
            }
            if meta.len() != expected.len() as u64 || fs::read(entry.path())? != expected {
                return Err("archive contents differ from the commit".into());
            }
        }
    }
    if !files.is_empty() {
        return Err("missing file in archive".into());
    }
    Ok(())
}

#[test]
fn require_the_exact_export_before_building_it() -> Check {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
    let temp = std::env::temp_dir().join(format!("kotovox-archive-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&temp)?;
    let dir = temp.join("package");
    fs::create_dir(&dir)?;
    let tree = concat!("100644 blob a\t.cargo/config.toml\0", "100755 blob b\tinstall.sh\0");
    let check = || {
        check_tree(&dir, "123", tree, |id| {
            Ok(match id {
                "a" => b"commit=$Format:%H$".to_vec(),
                "b" => b"test".to_vec(),
                _ => unreachable!(),
            })
        })
    };
    let config = dir.join(".cargo/config.toml");
    let script = dir.join("install.sh");
    fs::create_dir(dir.join(".cargo"))?;
    fs::write(&script, "test")?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    assert!(check().is_err());
    fs::write(&config, "commit=123")?;
    check()?;
    fs::write(&config, "commit=124")?;
    assert!(check().is_err());
    fs::write(&config, "commit=123")?;
    fs::write(&script, "edit")?;
    assert!(check().is_err());
    fs::write(&script, "test")?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o600))?;
    assert!(check().is_err());
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700))?;
    let extra = dir.join("fixture.wav");
    fs::write(&extra, [])?;
    let error = check().unwrap_err().to_string();
    assert!(!error.contains("fixture"));
    fs::remove_file(extra)?;
    check()?;
    let other = temp.join("original");
    fs::hard_link(&script, &other)?;
    assert!(check().is_err());
    fs::remove_file(&script)?;
    symlink(&other, &script)?;
    assert!(check().is_err());
    fs::remove_dir_all(temp)?;
    Ok(())
}
