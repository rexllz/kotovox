//! Check the same switches a user changes, with no microphone, models or personal data.
use std::fs;
use std::process::Command;

mod support;

#[test]
fn status_is_a_read_only_summary_of_independent_opt_ins() {
    let home = support::Home::new();
    let state = home.0.join("isolated");
    let run = |args: &[&str], success: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_kotovox-voice"))
            .current_dir(&home.0)
            .env_clear()
            .env("HOME", &home.0)
            .env("KOTOVOX_STATE", &state)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{out:?}");
        assert_eq!(out.stderr.is_empty(), success);
        assert!(!String::from_utf8_lossy(&out.stderr).contains("isolated"));
        String::from_utf8(out.stdout).unwrap()
    };
    let version = run(&["--version"], true);
    let check = |learning: &str, samples: &str, edits: &str| {
        let valid = ![learning, samples, edits].contains(&"unavailable");
        let output = run(&["--status"], valid);
        assert_eq!(
            output,
            format!(
                "{version}Pronunciation learning  {learning}\nDictation samples       {samples}\nEdit samples            {edits}\n"
            )
        );
    };
    check("off", "off", "off");
    assert!(!state.exists());
    run(&["--learn", "on"], true);
    check("on", "off", "off");
    run(&["--samples", "on"], true);
    check("on", "on", "off");
    run(&["--edits", "on"], true);
    check("on", "on", "on");
    run(&["--samples", "off"], true);
    check("on", "off", "off");
    run(&["--samples", "on"], true);
    run(&["--learn", "off"], true);
    check("off", "on", "off");

    // A summary must work even when reading the profile or scanning the samples would fail.
    fs::create_dir(state.join("pronunciations/profiles")).unwrap();
    let archive = state.join("test-samples");
    std::os::unix::fs::symlink("missing", archive.join("fixture")).unwrap();
    check("off", "on", "off");
    fs::write(archive.join("edits-enabled"), "invalid").unwrap();
    check("off", "on", "unavailable");
    fs::write(archive.join("enabled"), "invalid").unwrap();
    fs::write(state.join("pronunciations/enabled"), "invalid").unwrap();
    check("unavailable", "unavailable", "unavailable");
    assert_eq!(fs::read(archive.join("enabled")).unwrap(), b"invalid");
}
