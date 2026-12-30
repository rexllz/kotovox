//! Finds the names a project is about, so that they can be typed and spoken. Reads local files
//! only and prints what it would add.

use crate::{Args, Res};
use kotovox_core::config::{Paths, Words};
use kotovox_core::latin::{LatinWords, acceptable};
use kotovox_core::lexicon::Lexicon;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

/// A name must appear in this many places to count.
const OFTEN: usize = 3;
const MOST: usize = 100;
const LARGEST_FILE: u64 = 1 << 20;
const TEXT: [&str; 6] = ["md", "toml", "txt", "json", "yml", "yaml"];
const SKIP: [&str; 8] =
    ["target", "node_modules", "vendor", "dist", "build", "third_party", "LICENSES", "po"];

pub fn run(args: &Args) -> Res<()> {
    let paths = Paths::from_env();
    let file = paths.words();
    let known = Words::load(&file);
    let new: Vec<String> = if args.has("scan") {
        let folders = args.all("scan").chain(args.rest.iter().map(String::as_str));
        let mut counts = HashMap::new();
        for folder in folders {
            let path = Path::new(folder);
            if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
                return Err(format!("{folder}: expected a project directory").into());
            }
            scan(path, 0, &mut counts);
        }
        let lexicon = Lexicon::open(&paths.dictionary())?;
        let listed = LatinWords::parse(lexicon.latin());
        // A name that is also one Pinyin syllable, such as "hao", would get in the way of typing.
        let syllable = |w: &str| lexicon.syllables().iter().any(|s| s.eq_ignore_ascii_case(w));
        let known: HashSet<_> = known.words.iter().map(|w| w.to_ascii_lowercase()).collect();
        let mut found: Vec<_> = best_forms(counts)
            .into_iter()
            .filter(|(w, n)| {
                *n >= OFTEN && !known.contains(&w.to_ascii_lowercase()) && !listed.contains(w) && !syllable(w)
            })
            .collect();
        found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        found.truncate(MOST);
        found.into_iter().map(|(w, _)| w).collect()
    } else {
        if args.rest.iter().any(|w| w.trim().is_empty() || w.chars().any(char::is_control)) {
            return Err("each word must fit on one nonempty line".into());
        }
        let mut seen: HashSet<_> = known.words.iter().map(String::as_str).collect();
        args.rest.iter().map(|w| w.trim()).filter(|&w| seen.insert(w)).map(str::to_owned).collect()
    };
    if args.has("scan") && !args.has("save") {
        writeln!(std::io::stdout(), "{}", new.join("\n"))?;
        eprintln!("{} new names. Add --save to keep them in {}", new.len(), file.display());
        return Ok(());
    }
    if args.rest.is_empty() && !args.has("scan") {
        let mut out = std::io::stdout().lock();
        for word in &known.words {
            writeln!(out, "{word}")?;
        }
        return Ok(());
    }
    std::fs::create_dir_all(&paths.config)?;
    let ends_line = std::fs::read(&file).map_or(true, |t| t.is_empty() || t.ends_with(b"\n"));
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options.open(&file)?;
    let text: String = new.iter().map(|w| format!("{w}\n")).collect();
    out.write_all(format!("{}{text}", if ends_line { "" } else { "\n" }).as_bytes())?;
    writeln!(std::io::stdout(), "{} words added to {}", new.len(), file.display())?;
    Ok(())
}

fn scan(path: &Path, depth: usize, counts: &mut HashMap<String, usize>) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if depth > 0 && name.starts_with('.') {
        return;
    }
    let Ok(info) = std::fs::symlink_metadata(path) else { return };
    if info.is_dir() {
        if depth > 0 && (SKIP.contains(&name) || depth > 6) {
            return;
        }
        let entries = std::fs::read_dir(path).into_iter().flatten().flatten();
        entries.for_each(|e| scan(&e.path(), depth + 1, counts));
        return;
    }
    let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let lock = name.contains("lock") || name.starts_with("LICENSE");
    if !info.is_file() || info.len() > LARGEST_FILE || lock || !TEXT.contains(&kind) {
        return;
    }
    if let Ok(text) = std::fs::read_to_string(path) {
        for word in names(&text) {
            *counts.entry(word.into()).or_default() += 1;
        }
    }
}

/// Words made of letters only. Parts of links, hashes and longer identifiers do not count.
fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| {
        c.is_whitespace() || (!c.is_ascii() && c.is_alphabetic()) || "`\"'()[]{}<>,;，。、：（）".contains(c)
    })
    .map(|w| w.trim_matches(['.', ':', '*', '!', '?', '#', '=']))
    .filter(|w| w.len() > 2 && acceptable(w))
}

/// Joins spellings that differ only in case and keeps the most common one.
fn best_forms(counts: HashMap<String, usize>) -> Vec<(String, usize)> {
    let mut best: HashMap<String, (String, usize, usize)> = HashMap::new();
    for (word, n) in counts {
        let entry = best.entry(word.to_ascii_lowercase()).or_default();
        entry.2 += n;
        if (n, &word) > (entry.1, &entry.0) {
            (entry.0, entry.1) = (word, n);
        }
    }
    best.into_values().map(|(word, _, total)| (word, total)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_scan_skips_hidden_files_and_symbolic_links() {
        let dir = std::env::temp_dir().join(format!("kotovox-scan-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("docs.md"), "Velmor").unwrap();
        std::fs::write(dir.join(".hidden.md"), "Hidden").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join(".hidden.md"), dir.join("other.md")).unwrap();
        let mut counts = HashMap::new();
        scan(&dir, 0, &mut counts);
        assert_eq!(counts, [("Velmor".into(), 1)].into());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn finds_names_but_not_links_or_identifiers() {
        let text = "用 `niri` 和xremap。See https://example.com/niri or foo_bar, v2 (Niri).";
        let all: Vec<_> = names(text).collect();
        assert_eq!(all, ["niri", "xremap", "See", "Niri"]);
        let counts = [("Niri".to_string(), 1), ("niri".to_string(), 4)].into();
        assert_eq!(best_forms(counts), [("niri".to_string(), 5)]);
    }
}
