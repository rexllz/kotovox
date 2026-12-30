//! Run the same checks from a checkout or the uninstalled workflow template.
//! No models, input devices or running desktop are needed.

use std::path::Path;
use std::process::{Command, ExitCode};

#[cfg(unix)]
#[path = "ci/archive.rs"]
mod archive;

type Check = Result<(), Box<dyn std::error::Error>>;

fn run(cmd: impl AsRef<Path>, args: &[&str]) -> Check {
    let cmd = cmd.as_ref();
    eprintln!("+ {} {}", cmd.display(), args.join(" "));
    if !Command::new(cmd).args(args).status()?.success() {
        return Err(format!("{} failed", cmd.display()).into());
    }
    Ok(())
}

fn exclusions() -> Check {
    // Only invented paths. A global ignore file must not make this pass.
    let examples = [
        "saved/test-samples/1/enabled",
        "saved/pronunciations/enabled",
        "saved/profiles",
        "saved/.kotovox-edits.pending",
        "saved/memory.tsv.bak",
        "saved/words.txt",
        "saved/one-speaker.tsv",
        "saved/audio.wav",
        "saved/raw.txt",
        "saved/final.txt",
        "saved/timing.json",
        "saved/demo.private-report.md",
        "saved/typing.gguf",
        "saved/encoder.onnx",
        "saved/zh.kvd",
    ];
    let ignored = Command::new("git")
        .args(["-c", "core.excludesFile=/dev/null", "check-ignore", "--no-index", "--"])
        .args(examples)
        .output()?;
    if !ignored.status.success() || !std::str::from_utf8(&ignored.stdout)?.lines().eq(examples) {
        return Err("the ignore rules missed a private or generated fixture".into());
    }
    // A forced add bypasses ignore rules. Check the index separately and
    // keep the actual file names out of build logs.
    let tracked = Command::new("git")
        .args(["ls-files", "--cached", "--ignored", "--exclude-from=.gitignore"])
        .output()?;
    if !tracked.status.success() || !tracked.stdout.is_empty() {
        return Err("check for tracked private or generated files failed".into());
    }
    Ok(())
}

fn portable(lint: bool) -> Check {
    run("bash", &["-n", "install.sh"])?;
    if Path::new(".git").exists() {
        exclusions()?;
    }
    let packages = ["-p", "kotovox-core", "-p", "kotovox-lm", "-p", "kotovox-cli"];
    run("cargo", &[&["test", "--locked"][..], &packages].concat())?;
    if lint {
        run("cargo", &["fmt", "--all", "--", "--check"])?;
        run(
            "cargo",
            &[&["clippy", "--locked", "--all-targets"][..], &packages, &["--", "-D", "warnings"]].concat(),
        )?;
    }
    Ok(())
}

fn check_versions(release: &Path, expected: &str) -> Check {
    let query = |binary: &str, argument: &str| -> Result<String, Box<dyn std::error::Error>> {
        // A regular file cannot contain the user's mode marker or models.
        let output = Command::new(release.join(binary))
            .env("KOTOVOX_DATA", release.join(binary))
            .arg(argument)
            .output()?;
        if !output.status.success() {
            return Err(format!("{binary} {argument} failed").into());
        }
        Ok(String::from_utf8(output.stdout)?)
    };
    let cli = query("kotovox", "--version")?;
    let version = cli.trim().strip_prefix("Kotovox ").ok_or("missing CLI version")?;
    let voice = format!("Kotovox Voice {version} [{expected}]");
    if version.split_ascii_whitespace().next() != Some(env!("CARGO_PKG_VERSION"))
        || query("kotovox-voice", "--engine")? != format!("{expected}\n")
        || query("kotovox-voice", "--version")? != format!("{voice}\n")
    {
        return Err("check the CLI and speech helper versions and engine selection".into());
    }
    #[cfg(unix)]
    check_switches(&release.join("kotovox-voice"), &voice)?;
    Ok(())
}

// Exercise the installed command surface without exposing a real archive,
// launching a server or printing the commands' path-bearing diagnostics.
#[cfg(unix)]
fn check_switches(binary: &Path, version: &str) -> Check {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    let binary = binary.canonicalize()?;
    let home = std::env::temp_dir().canonicalize()?.join(format!("kotovox-switches-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&home)?;
    let result = (|| -> Check {
        let query = |args: &[&str], success: bool| -> Result<String, Box<dyn std::error::Error>> {
            let out = Command::new(&binary)
                .current_dir(&home)
                .env_clear()
                .env("HOME", &home)
                .args(args)
                .output()?;
            if out.status.success() != success || out.status.code().is_none() {
                return Err(format!("unexpected exit status for {args:?}").into());
            }
            Ok(String::from_utf8(out.stdout)?)
        };
        let check = |learn: &str, samples: &str, edits: &str| -> Check {
            let output = query(&["--status"], true)?;
            let expected = format!(
                "{version}\nPronunciation learning  {learn}\nDictation samples       {samples}\nEdit samples            {edits}\n"
            );
            if output != expected {
                return Err("unexpected build or opt-in status".into());
            }
            Ok(())
        };
        check("off", "off", "off")?;
        query(&["--edits", "on"], false)?;
        if query(&["--samples", "timing"], true)? != "No sample archive\n"
            || fs::read_dir(&home)?.next().is_some()
        {
            return Err("a read-only check created local state".into());
        }
        query(&["--learn", "on"], true)?;
        check("on", "off", "off")?;
        query(&["--samples", "on"], true)?;
        check("on", "on", "off")?;
        query(&["--edits", "on"], true)?;
        check("on", "on", "on")?;
        query(&["--samples", "off"], true)?;
        check("on", "off", "off")?;
        query(&["--samples", "on"], true)?;
        check("on", "on", "off")?;
        query(&["--learn", "off"], true)?;
        check("off", "on", "off")?;
        query(&["--samples", "off"], true)?;
        check("off", "off", "off")
    })();
    fs::remove_dir_all(&home)?;
    result
}

fn linux() -> Check {
    run("./install.sh", &["--help"])?;
    run("./install.sh", &["--build-only"])?;
    let target = std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into());
    let release = Path::new(&target).join("release");
    let voice = release.join("kotovox-voice");
    run(release.join("kotovox"), &["--help"])?;
    run(&voice, &["--help"])?;
    check_versions(&release, "verbatim")?;
    let check =
        |action, args: &[&str]| run("cargo", &[&[action, "--locked", "--workspace"][..], args].concat());
    check("test", &[])?;
    check("test", &["--examples"])?;
    check("clippy", &["--all-targets", "--", "-D", "warnings"])?;
    let docs = Command::new("cargo")
        .args(["doc", "--locked", "--workspace", "--no-deps"])
        .env("RUSTDOCFLAGS", "-D warnings -D missing-docs")
        .status()?;
    if !docs.success() {
        return Err("documentation failed".into());
    }
    Ok(())
}

#[cfg(unix)]
const TEMPLATE: &str = include_str!("../../../ci/private-report.md");

/// Exercise the draft privately, without a network client, diagnostics or user inputs.
#[cfg(unix)]
fn rehearse(dir: &Path, template: &str) -> Check {
    use std::fs::{self, OpenOptions};
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

    // If creation fails, the caller owns this path. Never clean it up.
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    let draft = dir.join("draft.md");
    let result = (|| -> Check {
        let mut text = String::from("Private practice report. No actual incident.\n");
        for (heading, example) in [
            ("Revision and platform", "Fixture build on an isolated Linux desktop."),
            ("Impact", "Only the imaginary test field is affected."),
            ("Minimal reproduction", "1. Open the empty fixture.\n2. Enter the invented example."),
            ("Expected result", "The test field is empty."),
            ("Observed result", "A placeholder remains."),
            ("Workaround", "Clear the fixture."),
        ] {
            let title = format!("\n## {heading}\n");
            if template.matches(&title).count() != 1 {
                return Err("private report template needs one of each heading".into());
            }
            text.push_str(&title);
            text.push_str(example);
            text.push('\n');
        }
        let create = || OpenOptions::new().write(true).create_new(true).mode(0o600).open(&draft);
        create()?.write_all(text.as_bytes())?;
        if !matches!(create(), Err(e) if e.kind() == ErrorKind::AlreadyExists)
            || fs::metadata(dir)?.permissions().mode() & 0o777 != 0o700
            || fs::metadata(&draft)?.permissions().mode() & 0o777 != 0o600
            || fs::read_to_string(&draft)? != text
        {
            return Err("private rehearsal failed".into());
        }
        Ok(())
    })();
    fs::remove_dir_all(dir)?;
    result
}

#[cfg(unix)]
fn report() -> Check {
    let dir = std::env::temp_dir().join(format!("kotovox-report-{}", std::process::id()));
    rehearse(&dir, TEMPLATE)?;
    println!("Synthetic private draft verified and removed. Nothing sent.");
    Ok(())
}

fn checks() -> Check {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    #[cfg(unix)]
    if let [check, directory] = args.as_slice()
        && check == "archive"
    {
        let extracted = std::env::current_dir()?.join(directory);
        std::env::set_current_dir(root)?;
        return archive::verify(&extracted);
    }
    let [check] = args.as_slice() else { return Err("choose one check".into()) };
    // The synthetic report uses the embedded template and a temporary
    // directory. It can run in isolation without mounting the checkout.
    #[cfg(unix)]
    if check == "report" {
        return report();
    }
    std::env::set_current_dir(root)?;
    match check.to_str().unwrap_or_default() {
        "portable" => portable(false),
        "stable" => portable(true),
        "speech" => run("cargo", &["test", "--locked", "-p", "kotovox-speech"]),
        "linux" => linux(),
        _ => Err("choose portable, stable, speech, linux, report or archive DIRECTORY".into()),
    }
}

fn main() -> ExitCode {
    match checks() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Check failed. {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(unix)]
#[test]
fn rehearsal_cleans_up_its_own_files_and_preserves_existing_drafts() -> Check {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    let parent = std::env::temp_dir().join(format!("kotovox-rehearsal-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&parent)?;
    let dir = parent.join("work");
    for invalid in [TEMPLATE.replace("## Impact", ""), format!("{TEMPLATE}\n## Impact\n")] {
        assert!(rehearse(&dir, &invalid).is_err());
        assert!(!dir.try_exists()?);
    }
    rehearse(&dir, TEMPLATE)?;
    assert!(!dir.try_exists()?);
    fs::create_dir(&dir)?;
    let existing = dir.join("draft.md");
    fs::write(&existing, "earlier fixture")?;
    assert!(rehearse(&dir, TEMPLATE).is_err());
    assert_eq!(fs::read_to_string(existing)?, "earlier fixture");
    fs::remove_dir_all(parent)?;
    Ok(())
}
