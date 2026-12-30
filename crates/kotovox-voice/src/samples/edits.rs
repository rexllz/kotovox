//! Attach compact replacement candidates to committed microphone samples.
//! Only this helper connection has the turn-to-directory mapping.
use super::{Clip, Consent, LIMIT, active, marker, owned, private, root, same, usage, write};
use kotovox_core::review::{self, Review};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const DATA: &str = "kotovox-edits.tsv";
const PENDING: &str = ".kotovox-edits.pending";
const FORMAT: &str = "KVE1";
const MAX_ROW: usize = 640;

fn digest(text: &str) -> String {
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn read(path: &Path, max: usize) -> io::Result<Option<String>> {
    let m = match path.symlink_metadata() {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !m.is_file() || !owned(&m) || m.len() > max as u64 {
        return Err(io::Error::other("invalid sample file"));
    }
    fs::read_to_string(path).map(Some)
}

fn decode(row: &str, original: &str) -> Option<Review> {
    let mut parts = row.strip_suffix('\n')?.splitn(3, '\t');
    if parts.next()? != FORMAT || parts.next()? != digest(original) {
        return None;
    }
    // An archived row is already associated with one clip. Its old socket ID is gone.
    let review = Review::from_fields(1, parts.next()?)?;
    (!review.edits.is_empty() && review.apply(original).is_some()).then_some(review)
}

struct Receipt {
    turn: u64,
    since: Instant,
    consent: Consent,
    folder: PathBuf,
    handle: File,
    checksum: String,
    draft: Option<String>,
}

#[derive(Default)]
pub struct Archive(VecDeque<Receipt>);

impl Archive {
    pub fn commit(&mut self, clip: Clip, consent: Consent, id: u64) -> io::Result<()> {
        self.store(&root(), clip, consent, id)
    }

    fn store(&mut self, path: &Path, clip: Clip, consent: Consent, id: u64) -> io::Result<()> {
        self.0.retain(|r| r.turn != id && r.since.elapsed() < review::LIFETIME);
        let Some(folder) = clip.store(path, LIMIT, &consent)? else { return Ok(()) };
        if id == 0 || clip.submitted.len() > review::MAX_BYTES || !consent.reviewable(path) {
            return Ok(());
        }
        if self.0.len() == review::TURNS {
            self.0.pop_front();
        }
        self.0.push_back(Receipt {
            turn: id,
            since: Instant::now(),
            consent,
            handle: File::open(&folder)?,
            folder,
            checksum: digest(&clip.submitted),
            draft: None,
        });
        Ok(())
    }

    pub fn review(&mut self, update: Review) -> io::Result<bool> {
        self.annotate(&root(), update, LIMIT)
    }

    fn annotate(&mut self, path: &Path, update: Review, limit: u64) -> io::Result<bool> {
        self.0.retain(|r| r.since.elapsed() < review::LIFETIME);
        let Some(index) = self.0.iter().position(|r| r.turn == update.turn) else {
            return Ok(false);
        };
        let r = &mut self.0[index];
        if !r.consent.reviewable(path) {
            self.0.remove(index);
            return Ok(false);
        }
        let dir = File::open(path)?;
        if dir.try_lock().is_err()
            || !r.consent.reviewable(path)
            || !private(&r.folder)
            || !same(&r.handle, r.folder.symlink_metadata()?)
        {
            return Ok(false);
        }
        let Some(original) = read(&r.folder.join("final.txt"), review::MAX_BYTES)? else {
            return Ok(false);
        };
        if r.checksum != digest(&original) || update.apply(&original).is_none() {
            return Ok(false);
        }
        let target = r.folder.join(DATA);
        // Only revise a draft this very connection wrote. Never replace a label
        // that a human, another process or a later review has already changed.
        if read(&target, MAX_ROW)? != r.draft {
            return Ok(false);
        }
        if update.edits.is_empty() {
            if r.draft.is_some() {
                fs::remove_file(target)?;
                r.draft = None;
            }
        } else {
            let Some(fields) = update.fields() else { return Ok(false) };
            let row = format!("{FORMAT}\t{}\t{fields}\n", r.checksum);
            if r.draft.as_ref() == Some(&row) || usage(path, false)?.saturating_add(row.len() as u64) > limit
            {
                return Ok(false);
            }
            let temp = r.folder.join(PENDING);
            write(&temp, row.as_bytes())?;
            if let Err(e) = fs::rename(&temp, target) {
                let _ = fs::remove_file(temp);
                return Err(e);
            }
            r.draft = Some(row);
        }
        if update.submitted {
            self.0.remove(index);
        }
        Ok(true)
    }
}

pub(super) fn disable(path: &Path) -> io::Result<()> {
    let flag = path.join(review::ENABLED);
    if marker(&flag).is_some() {
        fs::remove_file(flag)?;
    }
    Ok(())
}

fn folders(path: &Path) -> io::Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_name().as_encoded_bytes().iter().all(u8::is_ascii_digit) && private(&entry.path()) {
            folders.push(entry.path());
        }
    }
    folders.sort_unstable();
    Ok(folders)
}

// A user may have added their own labels, edited final.txt or moved a clip.
// Do not let a damaged row prevent inspection or revocation of other clips.
fn clear_row(path: &Path) -> io::Result<bool> {
    match read(path, MAX_ROW) {
        Ok(None) => Ok(true),
        Ok(Some(row)) if row.split_once('\t').is_some_and(|(tag, _)| tag == FORMAT) => {
            fs::remove_file(path)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn load(folder: &Path) -> io::Result<Option<(String, Review)>> {
    let Some(row) = read(&folder.join(DATA), MAX_ROW)? else { return Ok(None) };
    let bad = || io::Error::other("invalid or stale edit sample");
    let original = read(&folder.join("final.txt"), review::MAX_BYTES)?.ok_or_else(bad)?;
    let review = decode(&row, &original).ok_or_else(bad)?;
    Ok(Some((original, review)))
}

// The usual edit distance ignores spacing and case. Also check exact word
// spellings so a capitalization fix or a joined name is visible in the totals.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty())
}

// Keep ASCII identifiers whole. The two closest letters or digits on each
// side must survive. A repeated spelling has no unambiguous position.
fn site(text: &str, word: &str) -> Option<[Option<char>; 4]> {
    let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut occurrences = text.char_indices().filter_map(|(i, _)| {
        let (left, rest) = text.split_at(i);
        let right = rest.strip_prefix(word)?;
        if (word.starts_with(identifier) && left.ends_with(identifier))
            || (word.ends_with(identifier) && right.starts_with(identifier))
        {
            return None;
        }
        Some((left, right))
    });
    let (left, right) = occurrences.next()?;
    if occurrences.next().is_some() {
        return None;
    }
    let mut before = left.chars().rev().filter(|c| c.is_alphanumeric());
    let mut after = right.chars().filter(|c| c.is_alphanumeric());
    Some([before.next(), before.next(), after.next(), after.next()])
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Spellings {
    corrected: usize,
    original: usize,
    unresolved: usize,
}

impl Spellings {
    fn add(&mut self, before: &str, target: &str, heard: &str, review: &Review) {
        for edit in &review.edits {
            let old = site(before, &edit.original);
            let new = site(target, &edit.replacement);
            if old.is_none() || new.is_none() {
                self.unresolved += 1;
                continue;
            }
            match (site(heard, &edit.original) == old, site(heard, &edit.replacement) == new) {
                (false, true) => self.corrected += 1,
                (true, false) => self.original += 1,
                _ => self.unresolved += 1,
            }
        }
    }
}

struct Checked {
    templates: crate::learning::Coverage,
    dictionary: Option<std::sync::Arc<kotovox_core::lexicon::Lexicon>>,
}

#[derive(Default)]
struct Pairs {
    checked: usize,
    requested: usize,
    saved: usize,
    loaded: usize,
}

impl Pairs {
    fn observe(&mut self, (asked, stored): (bool, bool)) {
        self.checked += 1;
        self.requested += usize::from(asked);
        self.saved += usize::from(stored);
        self.loaded += usize::from(asked && stored);
    }

    fn summary(&self, kind: &str) -> String {
        if self.checked == 0 {
            return String::new();
        }
        let unit = if self.checked == 1 { "pair" } else { "pairs" };
        format!(
            "Template coverage for {} {kind} {unit}: {} requested, {} saved, {} loaded. ",
            self.checked, self.requested, self.saved, self.loaded
        )
    }
}

// These are partially corrected transcripts, not ground truth. Compare each
// replay with its archived submission and report only aggregate distances.
fn compare(
    path: &Path,
    mut replay: impl FnMut(&[f32]) -> crate::CliResult<(String, Option<Checked>)>,
) -> crate::CliResult<String> {
    use crate::bench::compare::{distance, normalize};
    let clips = if !path.try_exists()? {
        Vec::new()
    } else if private(path) {
        folders(path)?
    } else {
        return Err("expected private sample directory".into());
    };
    let (mut closer, mut equal, mut farther, mut exact) = (0, 0, 0, 0);
    let mut terms = Spellings::default();
    let (mut exact_pairs, mut expanded) = (Pairs::default(), Pairs::default());
    let mut latin = None;
    let (mut provisional, mut skipped) = (0, 0);
    for folder in clips {
        let (original, review) = match load(&folder) {
            Ok(None) => continue,
            Ok(Some(row)) => row,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        if !review.submitted {
            provisional += 1;
            continue;
        }
        let file = folder.join("audio.wav");
        if !file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && owned(&m) && m.len() <= (44 + 2 * super::MAX_FRAMES) as u64)
        {
            skipped += 1;
            continue;
        }
        let Ok(audio) = crate::audio::read_wav(&file) else {
            skipped += 1;
            continue;
        };
        // Reference edits are never passed into the decoder.
        let (text, coverage) = replay(&audio)?;
        if let Some(Checked { templates, dictionary }) = coverage {
            for edit in &review.edits {
                exact_pairs.observe(templates.requested_and_saved(&edit.original, &edit.replacement));
            }
            // A sample can say "web" while the feature key says "web coding".
            // Count these separately, only after recognition. Never combine
            // a request for one key with a template saved for another.
            if let Some(dict) = dictionary
                && let Some((heard, meant)) = review.expanded_pair(
                    &original,
                    &dict,
                    latin.get_or_insert_with(|| kotovox_core::latin::LatinWords::parse(dict.latin())),
                )
            {
                expanded.observe(templates.requested_and_saved(&heard, &meant));
            }
        }
        let reference = review.apply(&original).ok_or("stale edit sample")?;
        terms.add(&original, &reference, &text, &review);
        exact += usize::from(words(&text).eq(words(&reference)));
        let target = normalize(&reference);
        let before = distance(&target, &normalize(&original));
        let after = distance(&target, &normalize(&text));
        closer += usize::from(after < before);
        equal += usize::from(after == before);
        farther += usize::from(after > before);
    }
    let templates = exact_pairs.summary("edited") + &expanded.summary("expanded");
    Ok(format!(
        "Partial references: {} replayed, {closer} closer, {equal} equal distance, {farther} farther, \
         {exact} exact word sequences. Edits: {} corrected, {} original, {} unresolved. \
         {templates}{provisional} provisional skipped, {skipped} invalid skipped",
        closer + equal + farther,
        terms.corrected,
        terms.original,
        terms.unresolved
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Local,
    Stock,
    Pronunciation,
}

fn bench(path: &Path, mode: Mode) -> crate::CliResult {
    let mut speech = None;
    let summary = compare(path, |audio| {
        if speech.is_none() {
            let paths = crate::Paths::from_env();
            speech = Some(match mode {
                Mode::Stock => crate::Speech::stock(paths)?,
                _ => crate::Speech::load(paths)?,
            });
        }
        let engine = speech.as_mut().ok_or("could not load speech engine")?;
        let mut recording = engine.begin(None);
        let coverage = if mode == Mode::Pronunciation {
            Some(Checked {
                templates: crate::learning::replay(
                    &crate::Paths::from_env().pronunciations(),
                    &mut recording,
                )?,
                dictionary: engine.dictionary(),
            })
        } else {
            None
        };
        let result = engine.hear(&mut recording, audio)?;
        engine.forget();
        Ok((result, coverage))
    })?;
    match mode {
        Mode::Stock => writeln!(io::stdout(), "Stock verbatim, personal and desktop hints disabled")?,
        Mode::Local => writeln!(io::stdout(), "Local, pronunciation matching disabled")?,
        Mode::Pronunciation => writeln!(io::stdout(), "Local, read-only pronunciation comparison")?,
    }
    writeln!(io::stdout(), "{summary}")?;
    Ok(())
}

fn manage(path: &Path, action: &str) -> io::Result<String> {
    if !matches!(action, "on" | "off" | "status" | "clear") {
        return Err(io::Error::other("expected on, off, status, clear or bench"));
    }
    if action == "on" && !active(path) {
        return Err(io::Error::other("enable microphone samples first with --samples on"));
    }
    if !path.try_exists()? {
        return Ok("off  0 submitted  0 provisional  0 replacements".into());
    }
    if !private(path) {
        return Err(io::Error::other("expected private sample directory"));
    }
    let dir = File::open(path)?;
    dir.lock()?;
    let flag = path.join(review::ENABLED);
    if matches!(action, "off" | "clear") {
        disable(path)?;
    }
    let (mut submitted, mut provisional, mut replacements, mut skipped) = (0, 0, 0, 0);
    for folder in folders(path)? {
        if action == "clear" {
            for file in [DATA, PENDING] {
                skipped += usize::from(!clear_row(&folder.join(file))?);
            }
            continue;
        }
        match load(&folder) {
            Ok(Some((_, review))) => {
                submitted += usize::from(review.submitted);
                provisional += usize::from(!review.submitted);
                replacements += review.edits.len();
            }
            Ok(None) => {}
            Err(_) => skipped += 1,
        }
    }
    if action == "on" && active(path) && marker(&flag).is_none() {
        write(&flag, &[])?;
    }
    let state = if active(path) && marker(&flag).is_some() { "on" } else { "off" };
    let mut line =
        format!("{state}  {submitted} submitted  {provisional} provisional  {replacements} replacements");
    if skipped != 0 {
        line.push_str(&format!("  {skipped} invalid skipped"));
    }
    Ok(line)
}

pub fn command(args: &[String]) -> crate::CliResult {
    run(&root(), args)
}

fn run(path: &Path, args: &[String]) -> crate::CliResult {
    match args {
        [action] if action == "bench" => bench(path, Mode::Local),
        [action, flag] if action == "bench" && flag == "--stock" => bench(path, Mode::Stock),
        [action, flag] if action == "bench" && flag == "--pronunciation" => bench(path, Mode::Pronunciation),
        [action] => Ok(writeln!(io::stdout(), "{}", manage(path, action)?)?),
        _ => Err("expected --edits on|off|status|clear or bench [--stock|--pronunciation]".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::Home;
    use std::os::unix::fs::{MetadataExt, symlink};

    struct TestDir {
        path: PathBuf,
        _home: Home,
    }

    #[test]
    fn count_only_the_corrected_spelling_at_an_unambiguous_site() {
        let original = "先用code box打开，随后讨论qwen模型。";
        let review = Review {
            turn: 1,
            submitted: true,
            edits: [("code box", "Kotovox"), ("qwen", "Qwen")]
                .map(|(old, new)| review::Replacement {
                    offset: original.find(old).unwrap(),
                    original: old.into(),
                    replacement: new.into(),
                })
                .into(),
        };
        let target = review.apply(original).unwrap();
        for (text, counts) in [
            (original, [0, 2, 0]),
            (&target, [2, 0, 0]),
            ("先用 Kotovox 打开。随后讨论qwen模型的版本。", [1, 1, 0]),
            ("先用KotovoxKit打开，随后讨论Qwen3模型。", [0, 0, 2]),
            ("先用Kotovox打开，随后讨论Kotovox模型。", [0, 0, 2]),
            ("我在别处提到了Kotovox，随后讨论Qwen模型。", [1, 0, 1]),
            ("", [0, 0, 2]),
        ] {
            let mut terms = Spellings::default();
            terms.add(original, &target, text, &review);
            assert_eq!([terms.corrected, terms.original, terms.unresolved], counts);
        }
        assert!(site("哈哈哈", "哈哈").is_none());
        assert!(site("foo_CodeBox", "CodeBox").is_none());
    }

    #[test]
    fn conflicting_replay_flags_never_change_capture_settings() {
        let d = TestDir::new();
        let before = manage(&d.path, "status").unwrap();
        for args in [
            vec!["clear", "--stock"],
            vec!["on", "--pronunciation"],
            vec!["bench", "--stock", "--pronunciation"],
            vec!["bench", "--unknown"],
        ] {
            assert!(run(&d.path, &args.into_iter().map(String::from).collect::<Vec<_>>()).is_err());
            assert_eq!(manage(&d.path, "status").unwrap(), before);
        }
    }

    impl TestDir {
        fn new() -> Self {
            let home = Home::new();
            let path = home.0.join("samples");
            assert!(!path.try_exists().unwrap());
            assert!(manage(&path, "status").unwrap().starts_with("off"));
            assert!(manage(&path, "on").is_err());
            assert!(!path.try_exists().unwrap());
            super::super::manage(&path, "on").unwrap();
            Self { path, _home: home }
        }
    }

    const BEFORE: &str = "天晴以后走的时候。";
    fn clip() -> Clip {
        let mut c = Clip { raw: "原识别".into(), submitted: BEFORE.into(), ..Clip::default() };
        c.append(&[0.3, -0.3]);
        c
    }

    fn edit(id: u64, stage: &str) -> Review {
        Review::read(&format!("review\t{id}\t{stage}\t15\t的时候\t是吗")).unwrap()
    }

    #[test]
    fn an_annotation_is_separate_from_every_existing_file() {
        let d = TestDir::new();
        let root = &d.path;
        let mut archive = Archive::default();
        let early = Consent::at(root).unwrap();
        assert!(manage(root, "on").unwrap().starts_with("on"));
        archive.store(root, clip(), early, 1).unwrap();
        assert!(!archive.annotate(root, edit(1, "sent"), LIMIT).unwrap());
        let ready = Consent::at(root).unwrap();
        archive.store(root, clip(), ready, 2).unwrap();
        assert!(!archive.annotate(root, edit(3, "sent"), LIMIT).unwrap());
        assert!(archive.annotate(root, edit(2, "next"), LIMIT).unwrap());
        assert!(!archive.annotate(root, edit(2, "next"), LIMIT).unwrap());
        let folder = archive.0[0].folder.clone();
        let row = folder.join(DATA);
        assert_eq!(row.metadata().unwrap().mode() & 0o777, 0o600);
        let data = fs::read_to_string(&row).unwrap();
        assert!(data.ends_with("\tnext\t15\t的时候\t是吗\n"));
        assert!(!data.contains("天晴"));
        assert!(decode(&data, "同样长度走的时候。").is_none());
        assert_eq!(manage(root, "status").unwrap(), "on  0 submitted  1 provisional  1 replacements");
        let skipped = compare(root, |_| panic!("a draft must not be evaluated")).unwrap();
        assert!(skipped.contains("0 replayed"));
        assert!(archive.annotate(root, edit(2, "sent"), LIMIT).unwrap());
        assert!(!archive.annotate(root, edit(2, "next"), LIMIT).unwrap());
        let (original, review) = load(&folder).unwrap().unwrap();
        assert!(review.submitted);
        assert_eq!(review.apply(&original).unwrap(), "天晴以后走是吗。");
        assert_eq!(manage(root, "off").unwrap(), "off  1 submitted  0 provisional  1 replacements");
        for (out, outcome, label) in [
            ("天晴以后走是吗？", "1 closer", "1 corrected"),
            (BEFORE, "1 equal distance", "1 original"),
            ("", "1 farther", "1 unresolved"),
        ] {
            let summary = compare(root, |audio| {
                assert_eq!(audio.len(), 2);
                Ok((out.into(), None))
            })
            .unwrap();
            assert!(summary.contains(outcome) && summary.contains(label));
            assert!(!summary.contains("天晴") && !summary.contains("是吗"));
        }
        write(&folder.join("target.txt"), b"independent").unwrap();
        write(&folder.join("teacher.tsv"), b"labels").unwrap();
        assert!(manage(root, "clear").unwrap().starts_with("off  0 submitted"));
        assert!(!row.exists());
        for (file, value) in [
            ("raw.txt", "原识别"),
            ("final.txt", BEFORE),
            ("target.txt", "independent"),
            ("teacher.tsv", "labels"),
        ] {
            assert_eq!(fs::read_to_string(folder.join(file)).unwrap(), value);
        }
        assert!(folder.join("audio.wav").is_file());
        assert!(active(root));
    }

    #[test]
    fn undo_replacement_revocation_and_expiry_are_respected() {
        let d = TestDir::new();
        let root = &d.path;
        manage(root, "on").unwrap();
        let mut archive = Archive::default();
        for id in 0..=10 {
            archive.store(root, clip(), Consent::at(root).unwrap(), id).unwrap();
        }
        assert_eq!(archive.0.len(), review::TURNS);
        assert!(!archive.annotate(root, edit(1, "sent"), LIMIT).unwrap());
        archive.0[0].since -= review::LIFETIME;
        assert!(!archive.annotate(root, edit(3, "sent"), LIMIT).unwrap());
        assert!(archive.annotate(root, edit(4, "next"), LIMIT).unwrap());
        let mut replacement = edit(4, "next");
        replacement.edits[0].replacement = "是么".into();
        assert!(archive.annotate(root, replacement, LIMIT).unwrap());
        let row = archive.0[0].folder.join(DATA);
        assert!(fs::read_to_string(&row).unwrap().contains("是么"));
        assert!(archive.annotate(root, Review::read("review\t4\tsent").unwrap(), LIMIT).unwrap());
        assert!(!row.exists());
        assert!(!archive.annotate(root, edit(4, "next"), LIMIT).unwrap());
        manage(root, "off").unwrap();
        manage(root, "on").unwrap();
        assert!(!archive.annotate(root, edit(5, "sent"), LIMIT).unwrap());
        archive.store(root, clip(), Consent::at(root).unwrap(), 11).unwrap();
        super::super::manage(root, "off").unwrap();
        super::super::manage(root, "on").unwrap();
        assert!(manage(root, "status").unwrap().starts_with("off"));
        manage(root, "on").unwrap();
        assert!(!archive.annotate(root, edit(11, "sent"), LIMIT).unwrap());
        assert!(!Archive::default().annotate(root, edit(6, "sent"), LIMIT).unwrap());
    }

    #[test]
    fn template_counts_do_not_combine_a_word_and_its_phrase() {
        use kotovox_core::lexicon::{Builder, Lexicon};
        let d = TestDir::new();
        let root = &d.path;
        manage(root, "on").unwrap();
        let mut archive = Archive::default();
        let mut c = clip();
        c.submitted = "web coding".into();
        archive.store(root, c, Consent::at(root).unwrap(), 1).unwrap();
        let edit = Review::read("review\t1\tsent\t0\tweb\tvibe").unwrap();
        assert!(archive.annotate(root, edit, LIMIT).unwrap());
        let file = d._home.0.join("public.kvd");
        let mut b = Builder::default();
        b.add("好", "hao", 1);
        b.add_latin("web", 0);
        b.add_latin("coding", 1);
        b.add_latin("vibe", 1);
        b.write(&file).unwrap();
        let lexicon = std::sync::Arc::new(Lexicon::open(&file).unwrap());
        let phrase = ("web coding", "vibe coding");
        let check = |request| {
            compare(root, |_| {
                let templates = crate::learning::Coverage::example(request, phrase);
                let check = Checked { templates, dictionary: Some(lexicon.clone()) };
                Ok(("web coding".into(), Some(check)))
            })
            .unwrap()
        };
        let separate = check(("web", "vibe"));
        assert!(separate.contains("1 edited pair: 1 requested, 0 saved, 0 loaded"));
        assert!(separate.contains("1 expanded pair: 0 requested, 1 saved, 0 loaded"));
        let together = check(phrase);
        assert!(together.contains("1 expanded pair: 1 requested, 1 saved, 1 loaded"));
        assert!(!together.contains("coding"));
    }

    #[test]
    fn replay_counts_technical_spellings_separately_and_skips_bad_audio() {
        let d = TestDir::new();
        let root = &d.path;
        manage(root, "on").unwrap();
        let mut archive = Archive::default();
        for id in 1..=3 {
            let mut c = clip();
            c.submitted = "air dock".into();
            archive.store(root, c, Consent::at(root).unwrap(), id).unwrap();
            let edit = Review::read(&format!("review\t{id}\tsent\t0\tair dock\tAirDock")).unwrap();
            assert!(archive.annotate(root, edit, LIMIT).unwrap());
        }
        let mut outputs = ["air dock", "airdock", "AirDock。"].into_iter();
        let summary = compare(root, |_| Ok((outputs.next().unwrap().into(), None))).unwrap();
        assert!(summary.contains("3 equal distance") && summary.contains("1 exact word sequences"));
        assert!(summary.contains("1 corrected, 1 original, 1 unresolved"));
        let dir = folders(root).unwrap().remove(0);
        fs::write(dir.join("audio.wav"), "bad").unwrap();
        let summary = compare(root, |_| Ok(("AirDock".into(), None))).unwrap();
        assert!(summary.contains("2 replayed") && summary.contains("1 invalid skipped"));
    }

    #[test]
    fn stale_or_unrelated_labels_never_block_valid_rows_or_revocation() {
        let d = TestDir::new();
        let root = &d.path;
        manage(root, "on").unwrap();
        let mut archive = Archive::default();
        let mut folders = Vec::new();
        for id in 1..=4 {
            archive.store(root, clip(), Consent::at(root).unwrap(), id).unwrap();
            folders.push(archive.0.back().unwrap().folder.clone());
            assert!(archive.annotate(root, edit(id, "sent"), LIMIT).unwrap());
        }
        fs::write(folders[0].join("final.txt"), "different").unwrap();
        let manual = folders[1].join(DATA);
        fs::write(&manual, "my own labels").unwrap();
        let link = folders[2].join(DATA);
        fs::remove_file(&link).unwrap();
        symlink(folders[3].join(DATA), &link).unwrap();
        let counts = manage(root, "status").unwrap();
        assert!(counts.starts_with("on  1 submitted") && counts.ends_with("3 invalid skipped"));
        let checked = compare(root, |_| Ok((BEFORE.into(), None))).unwrap();
        assert!(checked.contains("1 replayed") && checked.ends_with("3 invalid skipped"));
        assert!(manage(root, "off").unwrap().starts_with("off"));
        assert!(manage(root, "clear").unwrap().ends_with("2 invalid skipped"));
        assert_eq!(fs::read_to_string(&manual).unwrap(), "my own labels");
        assert!(link.is_symlink());
        assert!(!folders[0].join(DATA).exists() && !folders[3].join(DATA).exists());
    }

    #[test]
    fn refuse_a_full_archive_a_busy_writer_a_changed_clip_and_an_untrusted_link() {
        let d = TestDir::new();
        let root = &d.path;
        manage(root, "on").unwrap();
        let mut archive = Archive::default();
        archive.store(root, clip(), Consent::at(root).unwrap(), 8).unwrap();
        let folder = archive.0[0].folder.clone();
        let file = folder.join(DATA);
        let full = usage(root, false).unwrap();
        assert!(!archive.annotate(root, edit(8, "sent"), full).unwrap());
        let lock = File::open(root).unwrap();
        lock.lock().unwrap();
        assert!(!archive.annotate(root, edit(8, "sent"), LIMIT).unwrap());
        drop(lock);
        let mut wrong = edit(8, "sent");
        wrong.edits[0].offset = 1;
        assert!(!archive.annotate(root, wrong, LIMIT).unwrap());
        assert!(!file.exists());
        let original = folder.join("final.txt");
        fs::write(&original, "同样长度走的时候。").unwrap();
        assert!(!archive.annotate(root, edit(8, "sent"), LIMIT).unwrap());
        fs::write(&original, BEFORE).unwrap();
        symlink(&original, &file).unwrap();
        assert!(archive.annotate(root, edit(8, "sent"), LIMIT).is_err());
        fs::remove_file(&file).unwrap();
        write(&file, b"other labels").unwrap();
        assert!(!archive.annotate(root, edit(8, "sent"), LIMIT).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), "other labels");
        fs::remove_file(&file).unwrap();
        fs::rename(&folder, root.join("retired")).unwrap();
        super::super::manage(&folder, "on").unwrap();
        write(&folder.join("final.txt"), BEFORE.as_bytes()).unwrap();
        assert!(!archive.annotate(root, edit(8, "sent"), LIMIT).unwrap());
    }
}
