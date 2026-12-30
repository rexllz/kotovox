//! Exercise both sides of the recorder's event queue without opening a microphone.
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

mod support;
use support::Home;

impl Home {
    fn play(&self, file: &str, commands: &[&str]) -> Vec<String> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_kotovox-voice"))
            .current_dir(&self.0)
            .env_clear()
            .env("HOME", &self.0)
            .args(["--play", file])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{}", commands.join("\n")).unwrap();
        drop(input);
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter(|line| !line.starts_with("meter\t"))
            .map(String::from)
            .collect()
    }
}

#[test]
fn queued_turns_keep_one_terminal_reply_each_and_disconnect_drops_the_last() {
    let home = Home::new();
    // Two silent PCM samples. An empty tap needs neither weights nor a sound device.
    let rate = kotovox_speech::features::RATE as u32;
    let mut wav = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data\x04\0\0\0\0\0\0\0");
    fs::write(home.0.join("tap.wav"), wav).unwrap();
    let replies = home.play(
        "tap.wav",
        &[
            "stop",
            "can-commit",
            "turn\t12",
            "start",
            "start",
            "stop",
            "stop",
            "submit-ms\t3",
            "committed",
            "correct\t12\told\tnew",
            "review\t12\tsent\t0\told\tnew",
            "transient",
            "start",
            "cancel",
            "cancel",
            "start",
            "stop",
            "start",
        ],
    );
    assert_eq!(replies, ["final\t", "final\t", "final\t"]);
    let replies = home.play("missing.wav", &["start", "cancel", "start", "stop", "start", "cancel"]);
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0], "final\t");
    assert!(replies[1].starts_with("error\t"));
    assert_eq!(replies[2], "final\t");
    fs::remove_file(home.0.join("tap.wav")).unwrap();
    assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);
}
