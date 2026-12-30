//! Offline teacher supervision for proposed local edits. Never print private text.
#[path = "common/linear.rs"]
mod linear;
use kotovox_core::{config::Paths, context::WIDTH, lm::LanguageModel};
use kotovox_lm::Llama;
use linear::{fit, probability};
use std::{collections::HashSet, fs, io::Write, os::unix::fs::OpenOptionsExt};

const SIZE: usize = 4 * WIDTH + 2;
type Row = ([f32; SIZE], bool);

struct Edit<'a> {
    start: usize,
    end: usize,
    replacement: &'a str,
    accept: bool,
}

fn parse<'a>(raw: &str, labels: &'a str) -> Result<Vec<Edit<'a>>, &'static str> {
    let mut edits = Vec::new();
    let mut ranges = Vec::new();
    for line in labels.lines() {
        let mut fields = line.split('\t');
        let action = fields.next();
        let anchor = fields.next().ok_or("missing anchor")?;
        let replacement = fields.next().ok_or("missing replacement")?;
        if anchor.is_empty() || anchor == replacement || fields.next().is_some() {
            return Err("invalid edit");
        }
        let start = raw.find(anchor).ok_or("stale anchor")?;
        if raw.rfind(anchor) != Some(start) {
            return Err("ambiguous anchor");
        }
        ranges.push((start, start + anchor.len()));
        let accept = match action {
            Some("accept") => true,
            Some("reject") => false,
            Some("unsure") => continue,
            _ => return Err("bad action"),
        };
        edits.push(Edit { start, end: start + anchor.len(), replacement, accept });
    }
    edits.sort_by_key(|e| e.start);
    ranges.sort_unstable();
    if ranges.windows(2).any(|p| p[0].1 > p[1].0) {
        return Err("overlapping edits");
    }
    Ok(edits)
}
fn apply(raw: &str, edits: &[Edit<'_>]) -> String {
    let mut result = raw.to_owned();
    for e in edits.iter().rev().filter(|e| e.accept) {
        result.replace_range(e.start..e.end, e.replacement);
    }
    result
}

fn features(lm: &Llama, raw: &str, e: &Edit<'_>) -> Row {
    let mut x = [0.; SIZE];
    x[0] = 1.;
    x[1] = f32::from(e.replacement.is_empty());
    let right: String = raw[e.end..].chars().take(16).collect();
    let reversed: String = right.chars().rev().collect();
    for (chunk, s) in
        x[2..].chunks_exact_mut(WIDTH).zip([&raw[..e.start], &reversed, &raw[e.start..e.end], e.replacement])
    {
        if let Some(v) = lm.features(s) {
            chunk.copy_from_slice(v.values());
        }
    }
    (x, e.accept)
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths = Paths::from_env();
    let lm = Llama::load(&paths.typing_model(), 4)?;
    let root = paths.memory.with_file_name("test-samples");
    let mut train = Vec::new();
    let mut test = Vec::new();
    let mut seen = HashSet::new();
    let mut count = 0;
    for id in std::env::args().skip(1) {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err("expected numeric clip ID".into());
        }
        let dir = root.join(id);
        let raw = fs::read_to_string(dir.join("raw.txt"))?;
        let labels = fs::read_to_string(dir.join("teacher.tsv"))?;
        let (role, labels) = labels.split_once('\n').ok_or("missing split")?;
        let rows = match role {
            "train" => &mut train,
            "test" => &mut test,
            _ => return Err("unknown split".into()),
        };
        let edits = parse(&raw, labels)?;
        if apply(&raw, &edits) != fs::read_to_string(dir.join("target.txt"))? {
            return Err("target mismatch".into());
        }
        rows.extend(edits.iter().map(|e| features(&lm, &raw, e)));
        if !seen.insert(raw) {
            return Err("duplicate utterance".into());
        }
        count += 1;
    }
    if !train.iter().any(|r| r.1) || !train.iter().any(|r| !r.1) || test.is_empty() {
        return Err("need train positives, negatives and held-out edits".into());
    }
    let weights = fit(&train);
    let threshold = 0.8;
    println!("clips={count} parameters={SIZE}");
    for (name, rows) in [("train", train), ("held_out", test)] {
        let mut matrix = [0; 4];
        for (x, wanted) in rows {
            let edit = probability(&weights, &x) >= threshold;
            matrix[usize::from(wanted) * 2 + usize::from(edit)] += 1;
        }
        println!(
            "{name} keep={} false_edit={} missed={} correct_edit={}",
            matrix[0], matrix[1], matrix[2], matrix[3]
        );
    }
    // Keep learned personal weights outside the checkout and the live helper.
    let run = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
    let out = paths.memory.with_file_name(format!("teacher-experiment-{run}.json"));
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(out)?;
    writeln!(f, "{}", serde_json::json!({"version":1,"threshold":threshold,"weights":weights.as_slice()}))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn excludes_uncertainty_and_keeps_rejected_edits() {
        let raw = "雨天他会提醒我，呃，带伞";
        let edits = parse(raw, "accept\t他\t它\nreject\t雨天\t\nunsure\t呃，\t").unwrap();
        assert_eq!(edits.len(), 2);
        assert_eq!(apply(raw, &edits), "雨天它会提醒我，呃，带伞");
    }
    #[test]
    fn refuses_stale_ambiguous_or_overlapping_labels() {
        for label in [
            "accept\t乙\t",
            "accept\t甲\t",
            "accept\t甲丙\t\nreject\t丙甲\t",
            "unsure\t甲丙\t\naccept\t丙甲\t",
        ] {
            assert!(parse("甲丙甲", label).is_err());
        }
    }
}
