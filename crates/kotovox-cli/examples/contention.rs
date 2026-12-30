//! Compare two release CLIs under the same CPU contention on Linux.
//! Run from the project root. Only the checked-in examples are converted.

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, thread};

type Check<T> = Result<T, Box<dyn std::error::Error>>;

struct Stop<'a>(&'a AtomicBool);

impl Drop for Stop<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn bench(binary: &OsStr, label: &str, interval: Option<u16>, path: &Path) -> Check<String> {
    let mut command = Command::new(binary);
    command.arg("bench");
    if let Some(ms) = interval {
        command.arg("--interval-ms").arg(ms.to_string());
    }
    let run = command
        .args(["docs/benchmarks.md", "--keys", "--threads", "4", "--words", "/dev/null", "--output"])
        .arg(path)
        .output()?;
    if !run.status.success() {
        return Err(format!("benchmark {label} failed. Check the binary and KOTOVOX_DATA").into());
    }
    let pages = fs::read_to_string(path)?;
    fs::remove_file(path)?;
    if pages.is_empty() {
        return Err("no first pages returned".into());
    }
    let stats = std::str::from_utf8(&run.stdout)?;
    let line = |keyword: &str| stats.lines().find(|line| line.starts_with(keyword));
    let totals = line("all ").ok_or("missing hit rates")?;
    let timing = stats.lines().find(|l| l.contains(" conversions:")).ok_or("missing latency data")?;
    println!("{label} {totals}\n{label} {timing}");
    if interval.is_some() {
        let response = stats.lines().find(|l| l.contains(" responses at ")).ok_or("missing paced data")?;
        println!("{label} {response}");
    }
    Ok(pages)
}

#[derive(Debug, Default, PartialEq)]
struct Changes {
    pages: usize,
    first: usize,
    gained: usize,
    lost: usize,
}

// Compare the whole ordered page including case and spaces. The CLI's first
// column independently tells us whether the top answer was accepted.
fn changes(a: &str, b: &str) -> Check<Changes> {
    fn row(line: &str) -> Check<(bool, [&str; 3], &str)> {
        let mut parts = line.splitn(5, '\t');
        let hit = match parts.next() {
            Some("1") => true,
            Some("0") => false,
            _ => return Err("missing first-choice score".into()),
        };
        let mut next = || parts.next().ok_or("incomplete candidate row");
        let case = [next()?, next()?, next()?];
        Ok((hit, case, next()?))
    }

    let mut result = Changes::default();
    if a.is_empty() || a.lines().count() != b.lines().count() {
        return Err("different or empty case sets".into());
    }
    for (left, right) in a.lines().zip(b.lines()) {
        let (was, left_case, old) = row(left)?;
        let (now, right_case, new) = row(right)?;
        if left_case != right_case {
            return Err("the benchmark cases or their order differ".into());
        }
        result.pages += usize::from(old != new);
        result.first += usize::from(old.split('\t').next() != new.split('\t').next());
        result.gained += usize::from(!was && now);
        result.lost += usize::from(was && !now);
    }
    Ok(result)
}

fn paired(mut run: impl FnMut(&str) -> Check<String>, report_changes: bool) -> Check<Option<Changes>> {
    let a = run("A")?;
    let b = run("B")?;
    if !report_changes && a != b {
        return Err("the final candidates differ".into());
    }
    if run("B")? != b || run("A")? != a {
        return Err("a build returned different pages on its second run".into());
    }
    report_changes.then(|| changes(&a, &b)).transpose()
}

fn scratch() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("kotovox-pages-{}", std::process::id()))
}

fn compare(
    older: &OsStr,
    newer: &OsStr,
    load: usize,
    interval: Option<u16>,
    report_changes: bool,
) -> Check<()> {
    if load > thread::available_parallelism()?.get() {
        return Err("use at most one competing thread per available CPU".into());
    }
    let done = AtomicBool::new(false);
    thread::scope(|scope| -> Check<()> {
        // Stop the competing threads before the scope joins, including on errors.
        let _stop = Stop(&done);
        for _ in 0..load {
            thread::Builder::new().spawn_scoped(scope, || {
                let mut n = 1u64;
                while !done.load(Ordering::Relaxed) {
                    // Keep the load in registers to minimize traffic to shared caches.
                    for _ in 0..32_000 {
                        n = n.wrapping_mul(9_236_411_515_404_045_991).wrapping_add(57);
                    }
                    std::hint::black_box(n);
                }
            })?;
        }
        println!("{load} competing threads. Columns are cases, first %, same case % and page %.");
        // Older CLIs may truncate an existing output path. Reserve a private
        // directory and clean up partial pages even after a failed conversion.
        let dir = scratch();
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir)?;
        let path = dir.join("pages.tsv");
        let run = |label: &str| bench(if label == "A" { older } else { newer }, label, interval, &path);
        let result = paired(run, report_changes);
        fs::remove_dir_all(dir)?;
        if let Some(diff) = result? {
            println!("Both sets of candidate pages repeat.");
            println!(
                "A to B: {} changed pages, {} changed first choices, {} gained, {} lost.",
                diff.pages, diff.first, diff.gained, diff.lost
            );
        } else {
            println!("All final candidate pages match.");
        }
        Ok(())
    })
}

fn main() -> Check<()> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let [older, newer, count, tail @ ..] = args.as_slice() else {
        return Err("usage: contention OLD_CLI NEW_CLI BUSY_THREADS [INTERVAL_MS] [--compare-pages]".into());
    };
    let (tail, report_changes) = match tail {
        [rest @ .., flag] if flag == "--compare-pages" => (rest, true),
        _ => (tail, false),
    };
    let interval = match tail {
        [] => None,
        [ms] => match ms.to_string_lossy().parse() {
            Ok(ms @ 1..=1000) => Some(ms),
            _ => return Err("the interval must be in 1..=1000 ms".into()),
        },
        _ => return Err("use only one interval".into()),
    };
    compare(older, newer, count.to_str().ok_or("invalid thread count")?.parse()?, interval, report_changes)
}

#[test]
fn a_failed_benchmark_stops_the_competing_thread() {
    let missing = OsStr::new("");
    assert!(compare(missing, missing, 1, None, false).is_err());
    assert!(!scratch().exists());
    fs::create_dir(scratch()).unwrap();
    assert!(compare(missing, missing, 0, None, true).is_err());
    // A collision must leave the other directory in place.
    fs::remove_dir(scratch()).unwrap();
}

#[test]
fn compare_only_matching_fixtures_and_count_gains_and_losses_separately() {
    let a = "0\td\tma\t吗\t马\t吗\n1\td\tni\t你\t你\n1\td\tgo\tGo\tGo\t过\t个\n";
    let b = "1\td\tma\t吗\t吗\t马\n0\td\tni\t你\t泥\n1\td\tgo\tGo\tGo\t个\t过\n";
    assert_eq!(changes(a, a).unwrap(), Changes::default());
    assert_eq!(changes(a, b).unwrap(), Changes { pages: 3, first: 2, gained: 1, lost: 1 });
    assert!(changes(a, &b.replace("ma", "mo")).is_err());
    assert!(changes(a, &b.replace("go", "Go")).is_err());
    assert!(changes(a, &b.replace("Go", "go")).is_err());
    assert!(changes(a, &b.lines().skip(1).collect::<Vec<_>>().join("\n")).is_err());
    assert!(changes("1\td\tni\t你", "1\td\tni\t你").is_err());
    assert!(changes("2\td\tni\t你\t你", "1\td\tni\t你\t你").is_err());
    assert!(changes("", "").is_err());
}

#[test]
fn comparison_is_opt_in_and_requires_each_build_to_repeat() {
    let a = "0\td\tma\t吗\t马";
    let b = "1\td\tma\t吗\t吗";
    let trial = |answers: [&str; 4], report| {
        let mut rows = ["A", "B", "B", "A"].into_iter().zip(answers);
        paired(
            |label| {
                let (expected, output) = rows.next().unwrap();
                assert_eq!(label, expected);
                Ok(output.into())
            },
            report,
        )
    };
    assert_eq!(trial([a; 4], false).unwrap(), None);
    assert!(trial([a, b, b, a], false).is_err());
    assert_eq!(trial([a, b, b, a], true).unwrap().unwrap().gained, 1);
    assert_eq!(trial([b, a, a, b], true).unwrap().unwrap().lost, 1);
    assert!(trial([a, b, a, a], true).is_err());
    assert!(trial([a, b, b, b], true).is_err());
}
