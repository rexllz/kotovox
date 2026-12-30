//! Keep labels and evaluation partitions outside the recognizer.
use super::{has_name, normalize, row};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Eq, PartialEq, Debug)]
pub(super) enum Split {
    Dev,
    Test,
}

impl Split {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "dev" => Some(Self::Dev),
            "test" => Some(Self::Test),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Options {
    pub stock: bool,
    pub stream: bool,
    pub topics: bool,
    pub split: Option<Split>,
    pub check: bool,
}

impl Options {
    pub fn parse(flags: &[String]) -> Result<Self, &'static str> {
        let mut options = Self::default();
        let mut flags = flags.iter().map(String::as_str);
        while let Some(flag) = flags.next() {
            match flag {
                "--stock" if !options.stock => options.stock = true,
                "--stream" if !options.stream => options.stream = true,
                "--topics" if !options.topics => options.topics = true,
                "--check" if !options.check => options.check = true,
                "--split" if options.split.is_none() => {
                    options.split = Some(
                        flags.next().and_then(Split::parse).ok_or("expected --split dev or --split test")?,
                    );
                }
                _ => return Err("unexpected or duplicate benchmark option"),
            }
        }
        if options.check && (options.stock || options.stream || options.topics || options.split.is_some()) {
            return Err("--check must be the only benchmark option");
        }
        if options.topics && (!options.stock || options.split.is_none()) {
            return Err("--topics needs --stock and --split dev or test");
        }
        Ok(options)
    }
}

type Id = [u8; 32];

/// Compare decoded mono PCM instead of file names or container metadata.
/// The IDs never leave this invocation.
pub(super) fn fingerprint(samples: &[f32]) -> Id {
    let mut digest = Sha256::new();
    let mut buffer = [0; 1024];
    for chunk in samples.chunks(buffer.len() / 2) {
        for (&sample, dst) in chunk.iter().zip(buffer.chunks_exact_mut(2)) {
            dst.copy_from_slice(&((sample * 32768.).round() as i16).to_le_bytes());
        }
        digest.update(&buffer[..chunk.len() * 2]);
    }
    digest.finalize().into()
}

pub(super) struct Item<'a> {
    pub file: &'a str,
    pub text: &'a str,
    pub target: Option<&'a str>,
    pub avoid: Option<&'a str>,
    pub line: usize,
    /// Opaque run of consecutive rows from one speaker, day and topic.
    pub field: usize,
    pub fingerprint: Option<Id>,
}

fn label_ok(label: &str) -> bool {
    label.is_empty()
        || (label.len() <= 96
            && label == label.trim()
            && !label.contains(char::is_control)
            && label.chars().any(char::is_alphanumeric))
}

fn group_ok(tag: &str) -> bool {
    (1..=64).contains(&tag.len()) && tag.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}

/// The legacy format is intentionally unpartitioned. In the eight-column
/// format validate *both* halves before decoding any selected row.
pub(super) fn load<'a>(
    source: &'a str,
    selection: Option<Split>,
    check: bool,
    mut read: impl FnMut(&str) -> Result<Vec<f32>, String>,
) -> Result<Vec<Item<'a>>, String> {
    let strict = selection.is_some() || check;
    let mut items = Vec::new();
    let mut groups = HashMap::new();
    let mut prompts = HashMap::new();
    let mut seen = HashSet::new();
    let mut has_speech = [false; 2];
    let mut personal = None;
    let mut previous = None;
    let mut field = 0;
    for (index, s) in source.lines().enumerate() {
        let line = index + 1;
        if s.is_empty() || s.starts_with('#') {
            continue;
        }
        if !strict {
            let (file,text,target) = row(s).ok_or_else(|| format!("line {line}: expected WAV, reference and optional name, tab-separated. Use --split for partitioned data"))?;
            items.push(Item { line, file, text, target, avoid: None, field: line, fingerprint: None });
            continue;
        }
        let fields: Vec<_> = s.split('\t').collect();
        let &[file, text, wanted, forbidden, split, speaker, day, topic] = fields.as_slice() else {
            return Err(format!(
                "line {line}: expected WAV, reference, target, unwanted term, split, speaker, day, topic"
            ));
        };
        let split = Split::parse(split).ok_or_else(|| format!("line {line}: expected dev or test"))?;
        let prompt = normalize(text);
        if file.trim().is_empty()
            || file.contains(char::is_control)
            || !label_ok(wanted)
            || !label_ok(forbidden)
            || (prompt.is_empty() && (!text.is_empty() || !wanted.is_empty() || !forbidden.is_empty()))
            || (!wanted.is_empty() && !has_name(text, wanted))
            || (!forbidden.is_empty()
                && has_name(&text.to_ascii_lowercase(), &forbidden.to_ascii_lowercase()))
        {
            return Err(format!("line {line}: invalid reference or conflicting target"));
        }
        if prompt.len() >= 6 && prompts.insert(prompt, split).is_some_and(|old| old != split) {
            return Err(format!("line {line}: repeated prompt across splits"));
        }
        // For one speaker, explicitly use 'self' throughout. Days and topics
        // must still be disjoint. Never mix personal and multi-speaker scores.
        let single = speaker.eq_ignore_ascii_case("self");
        if personal.replace(single).is_some_and(|old| old != single) {
            return Err(format!("line {line}: mixed personal and speaker-independent splits"));
        }
        for (field, tag) in [("speaker", speaker), ("day", day), ("topic", topic)] {
            if !group_ok(tag) {
                return Err(format!("line {line}: missing or invalid {field} tag"));
            }
            if field == "speaker" && single {
                continue;
            }
            if groups.insert((field, tag.to_ascii_lowercase()), split).is_some_and(|old| old != split) {
                return Err(format!("line {line}: {field} overlaps across splits"));
            }
        }
        let audio = read(file).map_err(|_| format!("line {line}: unreadable WAV"))?;
        if audio.is_empty() {
            return Err(format!("line {line}: empty WAV"));
        }
        let id = fingerprint(&audio);
        if !seen.insert(id) {
            return Err(format!("line {line}: repeated audio"));
        }
        has_speech[usize::from(split == Split::Test)] |= !text.is_empty();
        // No tag value is ever passed to recognition. Reset on boundaries
        // even if the intervening row belongs to the other split.
        let key = [speaker, day, topic].map(str::to_ascii_lowercase);
        if previous.as_ref() != Some(&key) {
            field += 1;
            previous = Some(key);
        }
        if selection.is_none_or(|want| want == split) {
            items.push(Item {
                line,
                field,
                file,
                text,
                target: (!wanted.is_empty()).then_some(wanted),
                avoid: (!forbidden.is_empty()).then_some(forbidden),
                fingerprint: Some(id),
            });
        }
    }
    if strict && has_speech != [true, true] {
        return Err("expected labeled speech in both dev and test".into());
    }
    if items.is_empty() {
        return Err("no audio to evaluate".into());
    }
    Ok(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "a.wav\t调试RiverBeam\tRiverBeam\triver beam\tdev\tone\td1\teditor";
    const B: &str = "b.wav\t说river beam\triver beam\tRiverBeam\ttest\ttwo\td2\tboat";
    fn valid(s: &str) -> bool {
        load(s, None, true, |p| Ok(vec![p.as_bytes()[0] as f32 / 256.; 4])).is_ok()
    }
    #[test]
    fn choose_a_split_after_validating_both_halves() {
        let both = format!("{A}\n{B}\nc.wav\t\t\t\ttest\ttwo\td2\tnoise\n");
        assert!(valid(&both));
        let rows =
            load(&both, Some(Split::Test), false, |p| Ok(vec![p.as_bytes()[0] as f32 / 256.; 4])).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].line, rows[0].target, rows[0].avoid), (2, Some("river beam"), Some("RiverBeam")));
        assert!(rows[1].text.is_empty());
        assert!(!valid(A));
        assert!(load(&both, Some(Split::Test), false, |_| Ok(vec![0.1])).is_err());
        assert!(load(&both, None, false, |_| panic!("legacy reader must not open audio")).is_err());
        for duplicate in [
            B.replace("two", "ONE"),
            B.replace("d2", "d1"),
            B.replace("boat", "editor"),
            B.replace("two", "self"),
            B.replace("river beam", "RiverBeam"),
            B.replace("b.wav", "another.wav"),
            B.replace("boat", ""),
            A.replace("dev\tone\td1\teditor", "test\ttwo\td2\tboat").replace("a.wav", "b.wav"),
        ] {
            assert!(!valid(&format!("{A}\n{duplicate}")));
        }
        let user = both.replace("one", "self").replace("two", "self");
        assert!(valid(&user));
        assert!(!valid(&user.replace("d2", "D1")));
    }

    #[test]
    fn topics_follow_the_recording_order_and_reset_across_skipped_rows() {
        let source = [
            B.to_owned(),
            B.replace("b.wav", "c.wav").replace("boat", "BOAT"),
            A.into(),
            B.replace("b.wav", "d.wav"),
            B.replace("b.wav", "e.wav").replace("two", "three"),
            B.replace("b.wav", "f.wav").replace("boat", "plane"),
        ]
        .join("\n");
        let rows = load(&source, Some(Split::Test), false, |path| Ok(vec![path.as_bytes()[0] as f32 / 256.]))
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.field).collect::<Vec<_>>(), [1, 1, 3, 4, 5]);
    }

    #[test]
    fn flags_and_labels_cannot_silently_select_a_different_profile() {
        let parse = |words: &str| {
            Options::parse(&words.split_ascii_whitespace().map(String::from).collect::<Vec<_>>())
        };
        for bad in [
            "--split",
            "--split none",
            "--stock --stock",
            "--check --stock",
            "--check --split dev",
            "--topics",
            "--topics --stock",
            "--topics --split dev",
            "--stock --split test --topics --topics",
            "--split dev --split test",
            "--other",
        ] {
            assert!(parse(bad).is_err());
        }
        let options = parse("--stream --split dev --stock").unwrap();
        assert!(options.stock && options.stream && options.split == Some(Split::Dev));
        assert!(parse("--check").unwrap().check);
        assert!(parse("--stock --split test --topics").unwrap().topics);
        assert!(parse("").is_ok());
        assert_eq!(fingerprint(&[0., 1. / 32768.]), fingerprint(&[-0., 1.01 / 32768.]));
    }
}
