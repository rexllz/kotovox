//! Files the user may edit. Everything has a default, so none of them has to exist.

use crate::latin;
use std::path::{Path, PathBuf};

/// Both local opt-ins use this name in separate state directories.
pub const ENABLED: &str = "enabled";

/// Workspace release plus the source identifier for this executable.
/// Keep the checkout override in the calling binary so that a new commit
/// alone does not force a reload of an unchanged Fcitx plugin.
pub fn build_version(checkout: Option<&str>) -> String {
    let suffix =
        source(checkout.unwrap_or_default(), option_env!("KOTOVOX_ARCHIVE_COMMIT").unwrap_or_default());
    format!("{}{suffix}", env!("CARGO_PKG_VERSION"))
}

fn source(revision: &str, archive: &str) -> String {
    if !revision.is_empty() {
        format!(" ({revision})")
    } else if matches!(archive.len(), 40 | 64) && archive.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!(" (archive {})", &archive[..12])
    } else {
        String::new()
    }
}

/// Where things are. `KOTOVOX_DATA` and `KOTOVOX_CONFIG` override the usual folders.
#[derive(Clone, Debug)]
pub struct Paths {
    /// Dictionary and models, replaceable by downloading them again.
    pub data: PathBuf,
    /// `config.toml` and `words.txt`
    pub config: PathBuf,
    /// Remembered choices.
    pub memory: PathBuf,
}

impl Paths {
    /// Resolve explicit KOTOVOX overrides first, then XDG paths and home defaults.
    /// Dictionary and models may also come from a distribution package.
    pub fn from_env() -> Self {
        let mut paths = Self::personal();
        if std::env::var_os("KOTOVOX_DATA").is_none_or(|v| v.is_empty()) {
            let shared = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty());
            paths.data = installed(paths.data, &shared.unwrap_or_else(|| SHARED.into()));
        }
        paths
    }
    fn personal() -> Self {
        let folder = |own: &str, xdg: &str, fallback: &str| {
            let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
            var(own).unwrap_or_else(|| {
                let home = || PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(fallback);
                var(xdg).unwrap_or_else(home).join("kotovox")
            })
        };
        Self {
            data: folder("KOTOVOX_DATA", "XDG_DATA_HOME", ".local/share"),
            config: folder("KOTOVOX_CONFIG", "XDG_CONFIG_HOME", ".config"),
            memory: folder("KOTOVOX_STATE", "XDG_STATE_HOME", ".local/state").join("memory.tsv"),
        }
    }
    /// Path of the compiled Chinese and Latin dictionary.
    pub fn dictionary(&self) -> PathBuf {
        self.data.join("zh.kvd")
    }
    /// Path of the character language model.
    pub fn typing_model(&self) -> PathBuf {
        self.data.join("typing.gguf")
    }
    /// Directory of the speech model and its tokenizer.
    pub fn voice_model(&self) -> PathBuf {
        self.data.join("voice")
    }
    /// Path of the personal word and correction list.
    pub fn words(&self) -> PathBuf {
        self.config.join("words.txt")
    }

    /// Opt-in pronunciation profiles, separate from the optional test recordings.
    pub fn pronunciations(&self) -> PathBuf {
        self.memory.with_file_name("pronunciations")
    }
    /// Optional local microphone replay archive.
    pub fn samples(&self) -> PathBuf {
        self.memory.with_file_name("test-samples")
    }
}

/// Where distributions put shared data unless `XDG_DATA_DIRS` says otherwise.
const SHARED: &str = "/usr/local/share:/usr/share";

/// A dictionary of one's own wins. Without one, use the first shared folder that has it.
fn installed(own: PathBuf, shared: &std::ffi::OsStr) -> PathBuf {
    let ready = |dir: &PathBuf| dir.join("zh.kvd").is_file();
    if ready(&own) {
        return own;
    }
    std::env::split_paths(shared)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("kotovox"))
        .find(ready)
        .unwrap_or(own)
}

#[derive(Clone, Debug, PartialEq)]
/// User preferences with safe defaults for missing or malformed settings.
pub struct Config {
    /// Accept regional variations of standard Pinyin.
    pub fuzzy: bool,
    /// Separate Chinese and Latin text with a space.
    pub spacing: bool,
    /// Convert punctuation according to the preceding character.
    pub punctuation: bool,
    /// Allow the frontend to start local voice capture.
    pub voice: bool,
    /// Candidates per page, from three to nine.
    pub page: usize,
    /// CPU workers for each model, including the calling thread.
    pub threads: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self { fuzzy: false, spacing: false, punctuation: true, voice: true, page: 5, threads: 4 }
    }
}

impl Config {
    /// Reads `name = value` lines, a subset of TOML. Returns what could not be understood.
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let (mut config, mut problems) = (Self::default(), Vec::new());
        for (number, line) in (1..).zip(text.lines()) {
            let line = line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let (name, value) = line.split_once('=').map_or((line, ""), |(n, v)| (n.trim(), v.trim()));
            let flag = match value {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
            let count =
                |range: std::ops::RangeInclusive<usize>| value.parse().ok().filter(|n| range.contains(n));
            let known = match name {
                "fuzzy" => flag.map(|v| config.fuzzy = v),
                "spacing" => flag.map(|v| config.spacing = v),
                "punctuation" => flag.map(|v| config.punctuation = v),
                "voice" => flag.map(|v| config.voice = v),
                "page" => count(3..=9).map(|v| config.page = v),
                "threads" => count(1..=32).map(|v| config.threads = v),
                _ => None,
            };
            if known.is_none() {
                problems.push(format!("line {number}: {line}"));
            }
        }
        (config, problems)
    }

    /// Load config.toml, reporting the number of invalid settings without their contents.
    pub fn load(paths: &Paths) -> Self {
        let file = paths.config.join("config.toml");
        let (config, problems) = Self::parse(&std::fs::read_to_string(&file).unwrap_or_default());
        if !problems.is_empty() {
            eprintln!("kotovox: {}: ignored {} invalid settings", file.display(), problems.len());
        }
        config
    }
}

/// The personal word list: names to recognize, and corrections for voice input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Words {
    /// Names and replacement spellings used as recognition hints.
    pub words: Vec<String>,
    /// `clock code => Claude Code`
    pub corrections: Vec<(String, String)>,
}

impl Words {
    /// Parse one name or voice correction per line, ignoring comments.
    pub fn parse(text: &str) -> Self {
        let mut all = Self::default();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match line.split_once("=>") {
                Some((heard, right)) if !heard.trim().is_empty() && !right.trim().is_empty() => {
                    all.corrections.push((heard.trim().into(), right.trim().into()));
                    all.words.push(right.trim().into());
                }
                Some(_) => {}
                None => all.words.push(line.into()),
            }
        }
        all
    }

    /// Read personal words, returning an empty list if unavailable.
    pub fn load(path: &Path) -> Self {
        Self::parse(&std::fs::read_to_string(path).unwrap_or_default())
    }

    /// The words that can be typed with letters alone.
    pub fn typed(&self) -> impl Iterator<Item = &str> {
        self.words.iter().map(String::as_str).filter(|w| latin::acceptable(w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_supplies_data_unless_the_user_has_a_dictionary() {
        let dir = std::env::temp_dir().join(format!("kotovox-shared-{}", std::process::id()));
        let (own, empty, full) = (dir.join("own"), dir.join("empty"), dir.join("full"));
        let data = full.join("kotovox");
        for folder in [&own, &empty.join("kotovox"), &data] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let list = std::env::join_paths([&PathBuf::from("relative"), &empty, &full]).unwrap();
        // A folder without a dictionary is not an installation.
        assert_eq!(installed(own.clone(), &list), own);
        std::fs::write(data.join("zh.kvd"), "").unwrap();
        assert_eq!(installed(own.clone(), &list), data);
        std::fs::write(own.join("zh.kvd"), "").unwrap();
        assert_eq!(installed(own.clone(), &list), own);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn checkout_revisions_take_precedence_over_archive_metadata() {
        for length in [40, 64] {
            let hash = "e".repeat(length);
            assert_eq!(source("", &hash), " (archive eeeeeeeeeeee)");
            assert_eq!(source("abc-modified", &hash), " (abc-modified)");
        }
        for invalid in ["", "placeholder", &"a".repeat(12), &"g".repeat(40), &"a汉".repeat(10)] {
            assert!(source("", invalid).is_empty());
        }
    }

    #[test]
    fn reads_settings_and_reports_mistakes() {
        let (c, problems) = Config::parse("# hi\nfuzzy = true # yes\npage=7\nthreads = 99\nspacng = true\n");
        assert_eq!(c, Config { fuzzy: true, page: 7, ..Default::default() });
        assert_eq!(problems, ["line 4: threads = 99", "line 5: spacng = true"]);
    }

    #[test]
    fn reads_words_and_corrections() {
        let w = Words::parse("# mine\nniri\n clock code => Claude Code\n=> x\nGPT-5\n");
        assert_eq!(w.words, ["niri", "Claude Code", "GPT-5"]);
        assert_eq!(w.corrections, [("clock code".into(), "Claude Code".into())]);
        assert_eq!(w.typed().collect::<Vec<_>>(), ["niri"]);
    }
}
