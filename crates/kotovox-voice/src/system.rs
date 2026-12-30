//! Names this computer is full of: installed applications, the projects somebody works on, and
//! running programs. People dictate about them, and no speech model knows them all.
//!
//! They are looked up when somebody starts to speak, and never stored.

use std::collections::HashSet;
use std::fs::{read_dir, read_link, read_to_string};
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// New programs and projects are noticed after this long.
const REFRESH: Duration = Duration::from_secs(60);
/// Every name can also be mistaken for something else, so more is not always better.
const MOST: usize = 256;
/// The kernel cuts the names of processes here.
const CUT: usize = 15;

/// The names, and when they were looked up.
#[derive(Default)]
pub struct System {
    names: Vec<String>,
    at: Option<Instant>,
}

impl System {
    /// All names, the best spelling of each first. Ordinary words are heard well without help, so
    /// those that the dictionary has in lower case are left out.
    pub fn names(&mut self, dictionary: &str) -> &[String] {
        if self.at.is_none_or(|at| at.elapsed() > REFRESH) {
            let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
            self.names = look(Path::new("/proc"), &data_dirs(&home), &home);
            let ordinary = words(dictionary);
            self.names.retain(|n| !ordinary.contains(n.to_ascii_lowercase().as_str()));
            self.at = Some(Instant::now());
        }
        &self.names
    }
}

/// The words of a dictionary that are written in lower case.
fn words(dictionary: &str) -> HashSet<&str> {
    let all = dictionary.lines().filter_map(|line| line.split('\t').next());
    all.filter(|word| !word.contains(|c: char| c.is_ascii_uppercase())).collect()
}

/// Data roots for installed launchers and input method registrations.
fn data_dirs(home: &Path) -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let own = var("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
    let shared = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let all = std::iter::once(own).chain(std::env::split_paths(&shared));
    all.filter(|p| p.is_absolute()).collect()
}

#[derive(Default)]
struct Found {
    names: Vec<String>,
    seen: HashSet<String>,
}

impl Found {
    fn add(&mut self, text: &str) {
        for word in text.split(|c: char| !c.is_ascii_alphabetic()) {
            if (3..=24).contains(&word.len())
                && self.names.len() < MOST
                && self.seen.insert(word.to_ascii_lowercase())
            {
                self.names.push(word.into());
            }
        }
    }
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    read_dir(folder).into_iter().flatten().flatten().map(|e| e.path())
}

fn name(path: &Path) -> &str {
    path.file_name().and_then(|n| n.to_str()).unwrap_or_default()
}

/// Folders with a Git repository, at most two levels below the home folder.
fn projects(home: &Path) -> Vec<PathBuf> {
    let disk = std::fs::metadata(home).ok().map(|m| m.dev());
    let visible = |path: &PathBuf| {
        // Not on other disks, because one of them could be a slow network.
        !name(path).starts_with('.')
            && std::fs::metadata(path).is_ok_and(|m| m.is_dir() && Some(m.dev()) == disk)
    };
    let mut all = Vec::new();
    for folder in entries(home).filter(visible) {
        if folder.join(".git").exists() {
            all.push(folder);
        } else {
            all.extend(entries(&folder).filter(visible).filter(|p| p.join(".git").exists()));
        }
    }
    all
}

/// Only the public display name in the primary group. Do not follow
/// application actions or read arbitrary project files for a spelling.
fn display_name(path: &Path, group: &str) -> Option<String> {
    const LIMIT: u64 = 128 * 1024;
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(LIMIT).read_to_string(&mut text).ok()?;
    let lines = text.lines().skip_while(|l| *l != group).skip(1).take_while(|l| !l.starts_with('['));
    let mut name = None;
    for line in lines {
        if matches!(line, "NoDisplay=true" | "Hidden=true") {
            return None;
        }
        if let Some(value) = line.strip_prefix("Name=") {
            name = Some(value.trim().to_owned());
        }
    }
    name
}

fn look(proc: &Path, data: &[PathBuf], home: &Path) -> Vec<String> {
    let mut found = Found::default();
    let projects = projects(home);
    let local: HashSet<_> = projects.iter().map(|p| name(p).to_ascii_lowercase()).collect();
    // Prefer a registered spelling to a lowercase directory name. The many
    // other input methods a distribution ships are poor vocabulary hints.
    for root in data {
        for (folder, suffix, section, require_project) in [
            ("applications", ".desktop", "[Desktop Entry]", false),
            ("fcitx5/inputmethod", ".conf", "[InputMethod]", true),
        ] {
            for file in entries(&root.join(folder)).filter(|p| name(p).ends_with(suffix)) {
                let Some(title) = display_name(&file, section) else { continue };
                if require_project && !local.contains(&title.to_ascii_lowercase()) {
                    continue;
                }
                found.add(&title);
            }
        }
    }

    let owner = |path: &Path| std::fs::metadata(path).ok().map(|m| m.uid());
    let me = owner(&proc.join("self"));
    let mut programs = Vec::new();
    let mut folders = HashSet::new();
    for process in entries(proc) {
        if me.is_none() || !name(&process).starts_with(|c: char| c.is_ascii_digit()) || owner(&process) != me
        {
            continue;
        }
        let title = read_to_string(process.join("comm")).unwrap_or_default();
        programs.extend(Some(title.trim_end().to_string()).filter(|t| t.len() < CUT));
        programs.extend(read_link(process.join("exe")).map(|exe| name(&exe).to_string()));
        folders.extend(read_link(process.join("cwd")));
    }

    for project in projects {
        found.add(name(&project));
    }
    let hidden = |f: &&Path| f.iter().any(|part| part.as_encoded_bytes().starts_with(b"."));
    let inside = folders.iter().filter_map(|f| f.strip_prefix(home).ok()).filter(|f| !hidden(f));
    for part in inside.flat_map(|f| f.iter()).filter_map(|part| part.to_str()) {
        found.add(part);
    }
    programs.iter().for_each(|p| found.add(p));
    found.names
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{create_dir_all, write};
    use std::os::unix::fs::symlink;

    #[test]
    fn finds_applications_projects_and_programs() {
        let fixture = crate::support::Home::new();
        let root = fixture.0.join("desktop");
        let (proc, apps, home) = (root.join("proc"), root.join("applications"), root.join("home"));
        for folder in ["proc/self", "proc/7", "proc/8", "proc/irq", "applications", "home/Private"] {
            create_dir_all(root.join(folder)).unwrap();
        }
        for folder in ["RiverDock/.git", "sky-lark5/.git", "plain", "deep/tide/src", ".secret/vault"] {
            create_dir_all(home.join("work").join(folder)).unwrap();
        }
        let entry =
            "[Desktop Entry]\nName[de]=Bernstein\nName=Amber Dock\n[Desktop Action x]\nName=New Window\n";
        write(apps.join("amber.desktop"), entry).unwrap();
        write(apps.join("helper.desktop"), "[Desktop Entry]\nName=Plumbing\nNoDisplay=true\n").unwrap();
        write(apps.join("notes.txt"), "[Desktop Entry]\nName=Notes\n").unwrap();
        write(proc.join("7/comm"), "amber\n").unwrap();
        write(proc.join("8/comm"), "a-very-long-nam\n").unwrap();
        write(proc.join("irq/comm"), "Interrupt\n").unwrap();
        symlink("/opt/bin/quill-server", proc.join("7/exe")).unwrap();
        symlink(home.join("work/deep/tide"), proc.join("7/cwd")).unwrap();
        symlink(home.join("work/.secret/vault"), proc.join("8/cwd")).unwrap();
        let mut names = look(&proc, std::slice::from_ref(&root), &home);
        assert_eq!(names[..2], ["Amber", "Dock"]);
        names.sort();
        let all = ["Amber", "Dock", "RiverDock", "deep", "lark", "quill", "server", "sky", "tide", "work"];
        assert_eq!(names, all);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(look(&proc, &[root], &home).is_empty());
        assert_eq!(words("server\nAmber\t1\ntide\t0\n"), HashSet::from(["server", "tide"]));
    }

    #[test]
    fn use_a_registered_spelling_only_for_a_matching_project() {
        let fixture = crate::support::Home::new();
        let root = fixture.0.join("desktop");
        let home = root.join("home");
        let methods = root.join("fcitx5/inputmethod");
        create_dir_all(&methods).unwrap();
        create_dir_all(home.join("src/waveloom/.git")).unwrap();
        write(methods.join("a.conf"), "[InputMethod]\nName=WaveLoom\n[Other]\nName=Other\n").unwrap();
        write(methods.join("b.conf"), "[InputMethod]\nName=Unused\n").unwrap();
        write(methods.join("c.conf"), "[Other]\nName=Fake\n").unwrap();
        create_dir_all(methods.join("directory.conf")).unwrap();
        let names = look(&root.join("proc"), std::slice::from_ref(&root), &home);
        assert_eq!(names, ["WaveLoom"]);
    }
}
