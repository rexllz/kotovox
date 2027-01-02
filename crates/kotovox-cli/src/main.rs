//! Command line for building dictionaries, trying conversions and measuring accuracy.

mod status;
mod words;

use kotovox_core::config::{Paths, Words};
use kotovox_core::{Converter, Options, lexicon, memory::Memory, scheme};
use std::error::Error;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const HELP: &str = "\
kotovox: local typing and voice input for mixed Chinese and English

Usage:
  kotovox status
      Compare Fcitx and its active speech helper with the installed files.
  kotovox --version
      Print the release number and the source revision when available.
  kotovox dict OUTPUT [--pinyin FILE]... [--latin FILE]... [--tech FILE]...
      Build a dictionary from Rime *.dict.yaml files and plain word lists.
  kotovox convert [--context TEXT] KEYS...
      Print the best candidates for each argument, or for each line of input.
  kotovox words [WORD]...
      Show the personal word list, or add words to it. Typing and voice both use it.
  kotovox words --scan FOLDER...
      List names used often in your projects that no list has yet. Add --save to keep them.
  kotovox bench FILE [--keys [--interval-ms N]] [--limit N] [--skip N] [--output FILE]
      Measure accuracy. FILE has tab-separated columns:
      category, mode, (ignored), context, keys, answers separated by '|'.
      --keys converts after every key, as in real typing, and reports latency percentiles.
      --interval-ms schedules a key every 1 to 1000 ms and also measures waiting time.
      --output creates a new file containing keys, answers and first-page candidates.

Options for convert and bench:
  --dict FILE     dictionary (default: $KOTOVOX_DATA/zh.kvd)
  --model FILE    language model (default: $KOTOVOX_DATA/typing.gguf)
  --threads N     inference threads (default: 4)
  --width N       search width (default: 8)
  --fuzzy         accept zh/z, ch/c, sh/s, ng/n, n/l and f/h
  --words FILE    personal word list (default: $KOTOVOX_CONFIG/words.txt)

KOTOVOX_DATA defaults to ~/.local/share/kotovox, or to the files of a system package
if there is no dictionary in it. KOTOVOX_CONFIG defaults to ~/.config/kotovox.
";

type Res<T> = Result<T, Box<dyn Error>>;

struct Args {
    flags: Vec<(String, String)>,
    rest: Vec<String>,
}

impl Args {
    fn parse(command: &str, args: impl Iterator<Item = String>) -> Res<Self> {
        let (mut flags, mut rest) = (Vec::new(), Vec::new());
        let mut args = args.peekable();
        while let Some(a) = args.next() {
            if a == "--" {
                rest.extend(args);
                break;
            }
            if let Some(name) = a.strip_prefix("--") {
                let allowed = matches!(
                    (command, name),
                    (_, "help")
                        | ("words", "scan" | "save")
                        | ("dict", "pinyin" | "tech" | "latin")
                        | ("convert" | "bench", "dict" | "model" | "threads" | "width" | "fuzzy" | "words")
                        | ("convert", "context")
                        | ("bench", "output" | "keys" | "interval-ms" | "limit" | "skip")
                );
                if !allowed {
                    return Err(format!("unknown option for {command}: --{name}").into());
                }
            }
            match a.strip_prefix("--") {
                Some(name @ ("keys" | "fuzzy" | "help" | "save")) => flags.push((name.into(), String::new())),
                Some(name) => {
                    let value = args
                        .next()
                        .filter(|v| !v.starts_with("--"))
                        .ok_or_else(|| format!("--{name} needs a value"))?;
                    flags.push((name.into(), value));
                }
                None => rest.push(a),
            }
        }
        let parsed = Self { flags, rest };
        if !parsed.has("help") {
            if matches!(command, "dict" | "bench") && parsed.rest.len() != 1 {
                return Err(format!("{command} needs exactly one file argument").into());
            }
            if parsed.has("save") && !parsed.has("scan") {
                return Err("--save requires --scan".into());
            }
            if parsed.has("interval-ms") && !parsed.has("keys") {
                return Err("--interval-ms requires --keys".into());
            }
            for (name, max) in [("threads", 32), ("width", 16), ("interval-ms", 1000)] {
                if !(1..=max).contains(&parsed.number(name, 1)?) {
                    return Err(format!("--{name} must be between 1 and {max}").into());
                }
            }
        }
        Ok(parsed)
    }
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.flags.iter().filter(move |f| f.0 == name).map(|f| f.1.as_str())
    }
    fn has(&self, name: &str) -> bool {
        self.all(name).next().is_some()
    }
    fn number(&self, name: &str, default: usize) -> Res<usize> {
        self.all(name)
            .last()
            .map_or(Ok(default), |v| v.parse().map_err(|_| format!("--{name}: not a number").into()))
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let result = Args::parse(&command, args).and_then(|args| match command.as_str() {
        _ if args.has("help") => help(),
        "" | "help" | "--help" | "-h" => help(),
        "status" if args.rest.is_empty() => status::run(),
        "--version" | "-V" if args.rest.is_empty() => status::version(),
        "dict" => dict(&args),
        "convert" => convert(&args),
        "bench" => bench(&args),
        "words" => words::run(&args),
        other => Err(format!("unknown command '{other}', try 'kotovox help'").into()),
    });
    if let Err(e) = result {
        // Consumers such as head can finish before we have printed every row.
        if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe) {
            return;
        }
        eprintln!("kotovox: {e}");
        std::process::exit(1);
    }
}

fn help() -> Res<()> {
    std::io::stdout().write_all(HELP.as_bytes())?;
    Ok(())
}

fn dict(args: &Args) -> Res<()> {
    let output = args.rest.first().ok_or("name the output file")?;
    let mut builder = lexicon::Builder::default();
    let read = |path: &str| std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"));
    for path in args.all("pinyin") {
        builder.add_rime(&read(path)?);
    }
    for path in args.all("latin") {
        builder.add_rime_latin(&read(path)?);
    }
    for path in args.all("tech") {
        for word in read(path)?.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            builder.add_latin(word, 1);
        }
    }
    let skipped = builder.skipped;
    let words = builder.write(output.as_ref())?;
    writeln!(
        std::io::stdout(),
        "{words} words, {skipped} lines skipped, {} bytes",
        std::fs::metadata(output)?.len()
    )?;
    Ok(())
}

fn load(args: &Args) -> Res<(Converter, Options)> {
    let paths = Paths::from_env();
    let file = |name: &str, default: PathBuf| args.all(name).last().map_or(default, PathBuf::from);
    let lexicon = lexicon::Lexicon::open(&file("dict", paths.dictionary()))?;
    let model = kotovox_lm::Llama::load(&file("model", paths.typing_model()), args.number("threads", 4)?)?;
    let rules = if args.has("fuzzy") { scheme::Rules::fuzzy() } else { scheme::Rules::default() };
    let scheme = scheme::Scheme::pinyin(lexicon.syllables(), rules);
    let mut converter = Converter::new(lexicon, scheme, Memory::default(), Box::new(model));
    Words::load(&file("words", paths.words())).typed().for_each(|w| converter.latin.add_personal(w));
    let mut options = Options::default();
    options.width = args.number("width", options.width)?;
    Ok((converter, options))
}

fn convert(args: &Args) -> Res<()> {
    let (mut converter, options) = load(args)?;
    let context = args.all("context").last().unwrap_or("");
    let mut out = std::io::stdout().lock();
    let mut show = |keys: &str| -> Res<()> {
        let start = Instant::now();
        let result = converter.convert(keys, context, options, &|| false).unwrap_or_default();
        let ms = start.elapsed().as_secs_f64() * 1e3;
        let texts: Vec<_> =
            result.candidates.iter().take(options.page + 2).map(|c| c.text.as_str()).collect();
        writeln!(out, "{keys}\t{ms:.1} ms\t{}", texts.join("\t"))?;
        Ok(())
    };
    if args.rest.is_empty() {
        for line in std::io::stdin().lock().lines() {
            show(line?.trim())?;
        }
    }
    args.rest.iter().try_for_each(|keys| show(keys))
}

/// Compares ignoring spaces, which are a matter of style, and optionally letter case.
fn same(a: &str, b: &str, case: bool) -> bool {
    let a = a.chars().filter(|c| !c.is_whitespace());
    let b = b.chars().filter(|c| !c.is_whitespace());
    if case { a.eq(b) } else { a.map(|c| c.to_ascii_lowercase()).eq(b.map(|c| c.to_ascii_lowercase())) }
}

fn latency(out: &mut impl Write, what: &str, times: &mut [Duration]) -> std::io::Result<()> {
    times.sort_unstable();
    let at = |p: usize| times[(times.len() * p).div_ceil(100) - 1].as_secs_f64() * 1e3;
    writeln!(
        out,
        "{} {what}: p50 {:.2} ms, p95 {:.2} ms, p99 {:.2} ms, max {:.2} ms",
        times.len(),
        at(50),
        at(95),
        at(99),
        at(100)
    )
}

fn bench(args: &Args) -> Res<()> {
    let path = args.rest.first().ok_or("name the test file")?;
    let (mut converter, options) = load(args)?;
    let (skip, limit) = (args.number("skip", 0)?, args.number("limit", usize::MAX)?);
    let text = std::fs::read_to_string(path)?;
    let mut output = args
        .all("output")
        .last()
        .map(|path| {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(path).map_err(|e| format!("{path}: {e}"))
        })
        .transpose()?;
    let mut groups: Vec<(String, [usize; 4])> = Vec::new();
    let mut times = Vec::new();
    let interval = Duration::from_millis(args.number("interval-ms", 0)? as u64);
    let mut scheduled: Option<Instant> = None;
    let mut responses = Vec::new();
    let cases = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.split('\t').collect::<Vec<_>>())
        .filter(|f| f.len() >= 6 && f[1] == "full");
    for f in cases.skip(skip).take(limit) {
        let (category, context, keys, answers) = (f[0], f[3], f[4], f[5]);
        if keys.is_empty() || !keys.is_ascii() {
            return Err("benchmark keys must be nonempty ASCII".into());
        }
        let mut result = Default::default();
        let from = if args.has("keys") { 1 } else { keys.len() };
        for end in from..=keys.len() {
            if let Some(due) = scheduled {
                let wait = due.saturating_duration_since(Instant::now());
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            let start = Instant::now();
            result = converter.convert(&keys[..end], context, options, &|| false).unwrap_or_default();
            let finished = Instant::now();
            times.push(finished - start);
            if !interval.is_zero() {
                // Keep the original cadence even when a slow key queues the
                // next one. Sleeping after each conversion would hide stalls.
                let due = scheduled.unwrap_or(start);
                responses.push(finished - due);
                scheduled = Some(due + interval);
            }
        }
        if !args.has("keys") {
            converter.clear_context();
        }
        let hit = |c: Option<&kotovox_core::Candidate>, case| {
            c.is_some_and(|c| answers.split('|').any(|a| same(&c.text, a, case)))
        };
        let top = hit(result.candidates.first(), false);
        let exact = hit(result.candidates.first(), true);
        let page = result.candidates.iter().take(options.page).any(|c| hit(Some(c), false));
        for name in [category, "all"].into_iter().take(if category == "all" { 1 } else { 2 }) {
            let i = groups.iter().position(|g| g.0 == name).unwrap_or_else(|| {
                groups.push((name.into(), [0; 4]));
                groups.len() - 1
            });
            let g = &mut groups[i].1;
            for (slot, yes) in g.iter_mut().zip([true, top, exact, page]) {
                *slot += usize::from(yes);
            }
        }
        if let Some(out) = &mut output {
            let texts: Vec<_> =
                result.candidates.iter().take(options.page).map(|c| c.text.as_str()).collect();
            writeln!(out, "{}\t{category}\t{keys}\t{answers}\t{}", u8::from(top), texts.join("\t"))?;
        }
    }
    if times.is_empty() {
        return Err("no full-mode cases selected".into());
    }
    groups.sort_by_key(|g| (g.0 == "all", g.0.clone()));
    let mut out = std::io::stdout().lock();
    writeln!(out, "{:<28}{:>6}{:>9}{:>11}{:>9}", "category", "cases", "first %", "same case", "page %")?;
    for (name, [count, top, exact, page]) in &groups {
        let percent = |n: usize| n as f64 * 100.0 / *count as f64;
        writeln!(
            out,
            "{name:<28}{count:>6}{:>9.1}{:>11.1}{:>9.1}",
            percent(*top),
            percent(*exact),
            percent(*page)
        )?;
    }
    latency(&mut out, "conversions", &mut times)?;
    if !responses.is_empty() {
        let name = format!("responses at {} ms intervals", interval.as_millis());
        latency(&mut out, &name, &mut responses)?;
    }
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("RssAnon")) {
            writeln!(out, "{}", line.split_whitespace().collect::<Vec<_>>().join(" "))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_the_slowest_of_eighteen_at_p95() {
        let mut out = Vec::new();
        let mut times = (1..=18).rev().map(Duration::from_millis).collect::<Vec<_>>();
        latency(&mut out, "responses", &mut times).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "18 responses: p50 9.00 ms, p95 18.00 ms, p99 18.00 ms, max 18.00 ms\n"
        );
    }

    #[test]
    fn rejects_invalid_options_before_touching_files() {
        let parse = |cmd, args: &str| Args::parse(cmd, args.split_whitespace().map(String::from));
        assert!(parse("bench", "cases.tsv --key").is_err());
        assert!(parse("bench", "cases.tsv --limit --keys").is_err());
        assert!(parse("bench", "cases.tsv --interval-ms 50").is_err());
        assert!(parse("bench", "cases.tsv --keys --interval-ms 0").is_err());
        assert!(parse("bench", "cases.tsv --keys --interval-ms 1001").is_err());
        assert!(parse("bench", "cases.tsv --keys --interval-ms 50").is_ok());
        assert!(parse("convert", "--threads 0 nihao").is_err());
        assert!(parse("convert", "--width 17 nihao").is_err());
        assert!(parse("dict", "out.kvd extra.kvd").is_err());
        assert!(parse("words", "--save").is_err());
        assert_eq!(parse("words", "-- --local").unwrap().rest, ["--local"]);
    }
}
