//! Shared metrics for offline replay and benchmark reports.
/// Ignore punctuation, spaces and case in replay comparisons.
pub fn normalize(text: &str) -> Vec<char> {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Counts on a shortest edit path. Break ties by keeping a matched
/// character, then substituting before deleting or inserting.
#[derive(Default, Debug, Clone, Copy, Eq, PartialEq)]
pub struct Errors {
    pub substitutions: usize,
    pub deletions: usize,
    pub insertions: usize,
}

impl Errors {
    pub fn total(&self) -> usize {
        self.substitutions + self.deletions + self.insertions
    }
}

/// Linear space in the length of the hypothesis, including the edit breakdown.
pub fn errors(reference: &[char], heard: &[char]) -> Errors {
    let mut row: Vec<_> =
        (0..=heard.len()).map(|insertions| Errors { insertions, ..Default::default() }).collect();
    for (i, a) in reference.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = Errors { deletions: i + 1, ..Default::default() };
        for (j, b) in heard.iter().enumerate() {
            let above = row[j + 1];
            let left = row[j];
            row[j + 1] = if a == b {
                diagonal
            } else if diagonal.total() <= above.total().min(left.total()) {
                Errors { substitutions: diagonal.substitutions + 1, ..diagonal }
            } else if above.total() <= left.total() {
                Errors { deletions: above.deletions + 1, ..above }
            } else {
                Errors { insertions: left.insertions + 1, ..left }
            };
            diagonal = above;
        }
    }
    row[heard.len()]
}

/// Count character insertions, deletions and substitutions.
pub fn distance(reference: &[char], heard: &[char]) -> usize {
    errors(reference, heard).total()
}
