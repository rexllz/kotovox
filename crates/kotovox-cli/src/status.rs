//! Compare this session's mapped files with the installed ones. No input
//! text, command lines, environment of other processes or network access is needed.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn version() -> super::Res<()> {
    let version = kotovox_core::config::build_version(option_env!("KOTOVOX_REVISION"));
    writeln!(io::stdout(), "Kotovox {version}")?;
    Ok(())
}

fn query(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn fcitx() -> Option<PathBuf> {
    // Ask the session bus for its owner. Other sessions can have their own Fcitx.
    let answer = query(
        "busctl",
        &[
            "--user",
            "--auto-start=no",
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            "s",
            "org.fcitx.Fcitx5",
        ],
    )?;
    let pid = answer.strip_prefix("u ")?.parse::<u32>().ok()?;
    Some(PathBuf::from(format!("/proc/{pid}")))
}

#[derive(Debug, PartialEq)]
enum State {
    Current,
    Replaced,
    Idle,
    Missing,
    Unknown,
}

// A renamed file can still be mapped at the old pathname with a deleted suffix.
// Keep spaces inside the path intact. Never include unrelated mappings in output.
fn mapped(maps: &str, path: &str, inode: u64) -> State {
    for row in maps.lines() {
        let mut fields = row.splitn(6, ' ');
        let Some(number) = fields.nth(4) else { continue };
        let name = fields.next().unwrap_or_default().trim_start();
        if name.strip_suffix(" (deleted)") == Some(path) {
            return State::Replaced;
        }
        if name == path {
            return match number.parse::<u64>() {
                Ok(n) if n == inode => State::Current,
                Ok(_) => State::Replaced,
                Err(_) => State::Unknown,
            };
        }
    }
    State::Idle
}

#[cfg(target_os = "linux")]
fn plugin(process: &Path, path: &Path) -> io::Result<State> {
    use std::os::unix::fs::MetadataExt;
    let path = fs::canonicalize(path)?;
    let maps = fs::read(process.join("maps"))?;
    Ok(mapped(&String::from_utf8_lossy(&maps), &path.to_string_lossy(), fs::metadata(path.as_path())?.ino()))
}

#[cfg(not(target_os = "linux"))]
fn plugin(_: &Path, _: &Path) -> io::Result<State> {
    Ok(State::Unknown)
}

fn voice(process: &Path, path: &Path) -> io::Result<State> {
    let path = fs::canonicalize(path)?;
    // The add-on launches the helper on Fcitx's main thread. Limit the check to
    // its direct children so a separate file transcription never looks live.
    let pid = process.file_name().ok_or(io::ErrorKind::InvalidData)?;
    let children = fs::read_to_string(process.join("task").join(pid).join("children"))?;
    let mut state = State::Idle;
    for child in children.split_whitespace().filter_map(|s| s.parse::<u32>().ok()) {
        let exe = process.with_file_name(child.to_string()).join("exe");
        let target = match fs::read_link(exe) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if target == path {
            return Ok(State::Current);
        }
        if target.as_os_str().as_encoded_bytes().strip_suffix(b" (deleted)")
            == Some(path.as_os_str().as_encoded_bytes())
        {
            // A superseded helper may still be exiting alongside the new one.
            state = State::Replaced;
        }
    }
    Ok(state)
}

/// The user's own installation wins, as in Fcitx and the add-on. Otherwise report
/// the one of a distribution package.
fn place(own: PathBuf, shared: &[&str]) -> PathBuf {
    if own.exists() {
        return own;
    }
    shared.iter().map(PathBuf::from).find(|path| path.exists()).unwrap_or(own)
}

pub fn run() -> super::Res<()> {
    version()?;
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is unset")?).join(".local");
    let library = place(
        home.join("lib/kotovox/libkotovox.so"),
        &["/usr/lib/fcitx5/libkotovox.so", "/usr/lib64/fcitx5/libkotovox.so"],
    );
    let helper = place(home.join("bin/kotovox-voice"), &["/usr/bin/kotovox-voice"]);
    let process = fcitx();
    let check = |path: &Path, inspect: fn(&Path, &Path) -> io::Result<State>| {
        if matches!(path.try_exists(), Ok(false)) {
            return State::Missing;
        }
        process.as_deref().and_then(|p| inspect(p, path).ok()).unwrap_or(State::Unknown)
    };
    let selected = query("fcitx5-remote", &["--check", "-n"]).filter(|name| !name.is_empty());
    let mut out = io::stdout().lock();
    writeln!(out, "Selected input method: {}", selected.as_deref().unwrap_or("unknown"))?;
    let typing = match check(&library, plugin) {
        State::Current => "running the installed file",
        State::Replaced => "update pending, sign out and back in to load it",
        State::Idle => "installed, not loaded from this location",
        State::Missing => "not installed",
        State::Unknown => "installed, running version unknown",
    };
    let speech = match check(&helper, voice) {
        State::Current => "running the installed file",
        State::Replaced => "running a previous file",
        State::Idle => "installed, no active helper from this location",
        State::Missing => "not installed",
        State::Unknown => "installed, running version unknown",
    };
    writeln!(out, "Fcitx plugin: {typing}\nVoice: {speech}")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_is_reported_unless_the_user_has_an_installation() {
        let dir = std::env::temp_dir().join(format!("kotovox-place-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (own, shared) = (dir.join("own.so"), dir.join("shared.so"));
        let list = ["/nowhere/libkotovox.so", shared.to_str().unwrap()];
        assert_eq!(place(own.clone(), &list), own);
        fs::write(&shared, "").unwrap();
        assert_eq!(place(own.clone(), &list), shared);
        fs::write(&own, "").unwrap();
        assert_eq!(place(own.clone(), &list), own);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn checks_the_exact_mapped_file_even_with_spaces() {
        let name = "/path with spaces/libkotovox.so";
        let row = format!("1000-2000 r-xp 00000000 08:01 12345      {name}");
        assert_eq!(mapped(&row, name, 12345), State::Current);
        assert_eq!(mapped(&row, name, 11111), State::Replaced);
        assert_eq!(mapped(&format!("{row} (deleted)"), name, 12345), State::Replaced);
        assert_eq!(mapped(&format!("{row}.bak"), name, 12345), State::Idle);
        assert_eq!(mapped("no mapping", name, 12345), State::Idle);
    }
}
