//! Isolated installer checks. The full offline build is opt-in.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::Path;
use std::process::Command;

#[test]
fn installer_rejects_unknown_options_and_symlink_roots() {
    let home = std::env::temp_dir().join(format!("kotovox-upgrade-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let run = |args: &[&str]| {
        Command::new("bash")
            .arg(&script)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &home)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_TARGET_DIR", home.join("target"))
            .env("KOTOVOX_CACHE_DIR", home.join("empty"))
            .output()
            .unwrap()
    };
    let help = run(&["--help"]);
    assert!(help.status.success());
    let stdout = String::from_utf8_lossy(&help.stdout);
    assert!(stdout.contains("--voice") && !stdout.contains("--voice-repair"));
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);

    let removed = run(&["--voice-repair"]);
    assert!(!removed.status.success());
    assert!(!home.join("target").exists());

    let bin = home.join(".local/bin/kotovox-voice");
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::write(&bin, "placeholder").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let voice = home.join(".local/share/kotovox/voice");
    let state = home.join(".local/state/kotovox");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("memory.tsv"), "fixture").unwrap();
    // A symbolic link below the installation root can point at another project's data.
    let external = home.join("external");
    fs::create_dir_all(&external).unwrap();
    fs::write(external.join("unrelated"), "fixture").unwrap();
    fs::create_dir_all(voice.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&external, &voice).unwrap();
    for option in ["--uninstall", "--voice"] {
        let denied = run(&[option]);
        assert!(!denied.status.success());
        assert!(String::from_utf8_lossy(&denied.stderr).contains("symbolic link"));
        assert!(bin.exists() && external.join("unrelated").exists());
    }
    fs::remove_file(&voice).unwrap();
    fs::rename(&external, &voice).unwrap();
    assert!(run(&["--uninstall"]).status.success());
    assert!(!bin.exists());
    assert_eq!(fs::read_to_string(state.join("memory.tsv")).unwrap(), "fixture");
    assert_eq!(fs::read_to_string(voice.join("unrelated")).unwrap(), "fixture");
    fs::remove_dir_all(home).unwrap();
}

/// Run explicitly with a read-only cache of the three pinned public artifacts.
/// A test home with spaces also exercises path quoting and the addon manifest.
#[test]
#[ignore = "set KOTOVOX_CACHE_DIR and cache the locked Cargo dependencies"]
fn offline_install_upgrade_and_removal() {
    let cache = std::fs::canonicalize(std::env::var_os("KOTOVOX_CACHE_DIR").expect("model cache")).unwrap();
    let home = std::env::temp_dir().join(format!("kotovox install {}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _remove = Remove(home.clone());
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../install.sh");
    let host = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let command = |path: &Path| {
        let mut c = Command::new(path);
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap())
            .env("HOME", &home)
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_TARGET_DIR", home.join("target"))
            .env("KOTOVOX_CACHE_DIR", &cache);
        for (key, default) in [("CARGO_HOME", ".cargo"), ("RUSTUP_HOME", ".rustup")] {
            c.env(key, std::env::var_os(key).unwrap_or_else(|| host.join(default).into()));
        }
        for key in ["CARGO_BUILD_JOBS", "RUSTUP_TOOLCHAIN"] {
            if let Some(value) = std::env::var_os(key) {
                c.env(key, value);
            }
        }
        c
    };
    let run = |path: &Path, args: &[&str]| {
        let result = command(path).args(args).output().unwrap();
        assert!(result.status.success(), "{args:?} {}", String::from_utf8_lossy(&result.stderr));
        String::from_utf8(result.stdout).unwrap()
    };
    let data = home.join(".local/share/kotovox");
    let bin = home.join(".local/bin");
    let helper = bin.join("kotovox-voice");
    let voice = data.join("voice");
    let assert_verbatim = || {
        assert_eq!(run(&helper, &["--engine"]).trim(), "verbatim");
        let cli = run(&bin.join("kotovox"), &["--version"]);
        let version = cli.trim().strip_prefix("Kotovox ").unwrap();
        let identity = run(&helper, &["--version"]);
        assert_eq!(identity.trim(), format!("Kotovox Voice {version} [verbatim]"));
        let summary = run(&helper, &["--status"]);
        assert_eq!(
            summary.strip_prefix(&identity).unwrap().split_whitespace().collect::<Vec<_>>(),
            ["Pronunciation", "learning", "off", "Dictation", "samples", "off", "Edit", "samples", "off"]
        );
        for option in ["--samples", "--learn", "--edits"] {
            assert_eq!(run(&helper, &[option, "status"]).split_whitespace().next(), Some("off"));
        }
        assert!(!voice.join("repair").exists());
    };

    run(&script, &[]);
    assert!(run(&bin.join("kotovox"), &["convert", "nihao"]).contains("\t你好"));
    assert!(!voice.exists() && !helper.exists());
    assert!(home.join(".local/share/fcitx5/inputmethod/kotovox.conf").is_file());

    // Exercise the installed manifest and C++ callbacks in a headless Fcitx
    // instance. No display, input devices, desktop frontends or session bus.
    let profile = home.join(".config/fcitx5");
    let state = home.join(".local/state/kotovox");
    fs::create_dir_all(&profile).unwrap();
    fs::create_dir_all(&state).unwrap();
    fs::write(
        profile.join("profile"),
        "[Groups/0]\nName=Test\nDefault Layout=us\nDefaultIM=kotovox\n\
         [Groups/0/Items/0]\nName=keyboard-us\n[Groups/0/Items/1]\nName=kotovox\n[GroupOrder]\n0=Test\n",
    )
    .unwrap();
    fs::write(state.join("memory.tsv"), "nihao\t泥号\t2,5\t10\n").unwrap();
    let flags = run(Path::new("pkg-config"), &["--cflags", "--libs", "Fcitx5Core", "Fcitx5Utils"]);
    let entry = home.join("entry");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../kotovox-fcitx/tests/entry.cpp");
    let build = command(Path::new("c++"))
        .arg("-std=c++20")
        .arg(source)
        .args(flags.split_whitespace())
        .arg("-o")
        .arg(&entry)
        .output()
        .unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    // Enable the voice key for the protocol fixture before installing any
    // speech binary or weights. The fixture runs itself as a fake helper.
    fs::create_dir(&voice).unwrap();
    run(&entry, &["--disable=all", "--enable=kotovox", "--verbose=default=2"]);
    fs::remove_dir(&voice).unwrap();

    // The three-file cache cannot satisfy an accidental Repair download.
    run(&script, &["--voice"]);
    assert_verbatim();
    run(&script, &["--voice"]);
    assert_verbatim();
    run(&script, &["--voice-verbatim"]);
    assert_verbatim();
    let tokens = voice.join("tokens.txt");
    let installed = run(&helper, &["-V"]);
    fs::remove_file(&tokens).unwrap();
    run(&script, &["--no-voice"]);
    assert!(!tokens.exists() && helper.is_file());
    assert_eq!(run(&helper, &["--version"]), installed);
    let model = data.join("typing.gguf");
    fs::write(data.join("typing.gguf.~1~"), "prior").unwrap();
    fs::write(&model, "damaged").unwrap();
    run(&script, &[]);
    assert!(tokens.is_file());
    assert_eq!(fs::read_to_string(data.join("typing.gguf.~1~")).unwrap(), "prior");
    assert_eq!(fs::read_to_string(data.join("typing.gguf.~2~")).unwrap(), "damaged");
    assert_verbatim();
    let foreign = voice.join("unrelated");
    fs::write(&foreign, "fixture").unwrap();
    run(&script, &["--uninstall"]);
    assert!(!model.exists() && !helper.exists() && !tokens.exists());
    assert!(!home.join(".local/share/fcitx5/addon/kotovox.conf").exists());
    assert_eq!(fs::read_to_string(foreign).unwrap(), "fixture");
}
