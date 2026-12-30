//! Small, opt-in replay annotations. Never send the field, its boundaries or keystrokes.
//! The spelling classifier and the pronunciation learner have their own stricter rules.

use crate::{latin, lexicon::Lexicon, measure, revision};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

/// Separate local opt-in marker within the replay archive.
pub const ENABLED: &str = "edits-enabled";
/// Limit the exposure of one utterance and bound the feedback message.
pub const MAX_EDITS: usize = 4;
/// Only accept changes made within five minutes of the original submission.
pub const LIFETIME: Duration = Duration::from_secs(300);
/// A line can hold this many outstanding microphone requests.
pub const TURNS: usize = crate::topic::TURNS;
/// Limit annotation work independently of the length of a recording.
pub const MAX_BYTES: usize = 4096;

/// One literal replacement, relative to the immutable transcript submitted by the IME.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replacement {
    /// UTF-8 byte offset in the original submission, not in the application.
    pub offset: usize,
    /// The exact slice that used to be here.
    pub original: String,
    /// The replacement only, without surrounding words.
    pub replacement: String,
}

fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}')
}

fn fragment(s: &str) -> bool {
    if s.is_empty() || s.len() > 48 {
        return false;
    }
    if s.chars().all(han) {
        return s.chars().count() <= 8;
    }
    s.split(' ').count() <= 3 && s.split(' ').all(latin::acceptable)
}

impl Replacement {
    pub(crate) fn valid(&self) -> bool {
        if self.offset >= MAX_BYTES || self.original == self.replacement {
            return false;
        }
        // A mixed number, letter and Han reading is only allowed for a known
        // measurement with an unchanged value. Keep the wire format one line.
        if measure::valid(&self.replacement) {
            return self.original.len() <= 48
                && self.original.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || han(c))
                && measure::corrected(&self.original, &self.replacement, &self.replacement);
        }
        fragment(&self.original)
            && fragment(&self.replacement)
            && !(self.original.chars().all(measure::numeric)
                && self.replacement.chars().all(measure::numeric))
    }
}

/// The most recent assessment of a single committed turn. An empty list retracts
/// an earlier provisional assessment. It never creates an example on its own.
#[derive(Debug, PartialEq, Eq)]
pub struct Review {
    /// Identifier scoped to one helper connection.
    pub turn: u64,
    /// True for submission, false for a comparison before the next dictation.
    pub submitted: bool,
    /// Ordered, non-overlapping replacements with original byte offsets.
    pub edits: Vec<Replacement>,
}

impl Review {
    fn valid(&self) -> bool {
        self.turn != 0
            && self.edits.len() <= MAX_EDITS
            && self.edits.iter().all(Replacement::valid)
            && self.edits.windows(2).all(|w| w[0].offset + w[0].original.len() <= w[1].offset)
    }

    /// Encode a single optional message on the private helper socket.
    pub fn message(&self) -> Option<String> {
        Some(format!("review\t{}\t{}\n", self.turn, self.fields()?))
    }

    /// Tab-separated stage and triples, without the connection-local ID.
    pub fn fields(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let mut line = String::from(if self.submitted { "sent" } else { "next" });
        for e in &self.edits {
            line.push_str(&format!("\t{}\t{}\t{}", e.offset, e.original, e.replacement));
        }
        Some(line)
    }

    /// Parse one message without its newline, rejecting partial edits.
    pub fn read(line: &str) -> Option<Self> {
        let (turn, fields) = line.strip_prefix("review\t")?.split_once('\t')?;
        if turn.len() > 20 || !turn.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Self::from_fields(turn.parse().ok()?, fields)
    }

    /// Decode a bounded set of fields associated with a known turn.
    pub fn from_fields(turn: u64, line: &str) -> Option<Self> {
        if line.len() > 512 {
            return None;
        }
        let mut fields = line.split('\t');
        let submitted = match fields.next()? {
            "sent" => true,
            "next" => false,
            _ => return None,
        };
        let mut edits = Vec::new();
        while let Some(offset) = fields.next() {
            if edits.len() == MAX_EDITS || !offset.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            edits.push(Replacement {
                offset: offset.parse().ok()?,
                original: fields.next()?.into(),
                replacement: fields.next()?.into(),
            });
        }
        let review = Self { turn, submitted, edits };
        review.valid().then_some(review)
    }

    /// Recover a partial reference for local evaluation. Refuse stale or misaligned edits.
    pub fn apply(&self, original: &str) -> Option<String> {
        if !self.valid() || original.len() > MAX_BYTES {
            return None;
        }
        let mut result = original.to_owned();
        for e in self.edits.iter().rev() {
            let range = e.offset..e.offset + e.original.len();
            if original.get(range.clone())? != e.original {
                return None;
            }
            result.replace_range(range, &e.replacement);
        }
        Some(result)
    }
}

// Equality guards for the parts of the line outside the dictations. Keep neither
// a copy nor a persistent fingerprint of the editor's other text.
#[derive(PartialEq, Eq)]
struct Edge(usize, u64);

impl Edge {
    fn of(s: &str) -> Self {
        let mut hash = DefaultHasher::new();
        s.hash(&mut hash);
        Self(s.len(), hash.finish())
    }
}

struct Turn {
    id: u64,
    start: usize,
    proposed: bool,
}

/// Adjacent recordings are aligned once. A change spanning their boundary
/// cannot be attributed to either recording.
pub(crate) struct Pending {
    since: Instant,
    left: Edge,
    right: Edge,
    expected: Edge,
    original: String,
    turns: Vec<Turn>,
}

impl Pending {
    pub(crate) fn add(
        previous: Option<Self>,
        before: &str,
        after: &str,
        text: &str,
        id: u64,
    ) -> Option<Self> {
        if id == 0 || text.is_empty() || text.len() > MAX_BYTES || text.contains(char::is_control) {
            return None;
        }
        let before = before.rsplit('\n').next()?;
        let after = after.split('\n').next()?;
        let end = Edge::of(after);
        let mut pending = previous
            .filter(|p| {
                p.since.elapsed() < LIFETIME
                    && p.turns.len() < TURNS
                    && p.original.len() + text.len() <= MAX_BYTES
                    && p.right == end
                    && p.left.0 <= before.len()
                    && before.get(..p.left.0).is_some_and(|s| Edge::of(s) == p.left)
                    && Edge::of(&before[p.left.0..]) == p.expected
            })
            .unwrap_or_else(|| Self {
                since: Instant::now(),
                left: Edge::of(before),
                right: end,
                expected: Edge::of(""),
                original: String::new(),
                turns: Vec::new(),
            });
        pending.turns.push(Turn { id, start: pending.original.len(), proposed: false });
        pending.original.push_str(text);
        // No additional field text survives the call.
        pending.expected = Edge::of(&[&before[pending.left.0..], text].concat());
        Some(pending)
    }

    pub(crate) fn compare(
        &mut self,
        written: &str,
        lexicon: &Lexicon,
        submitted: bool,
        output: &mut Vec<Review>,
    ) {
        if self.since.elapsed() >= LIFETIME {
            return;
        }
        let Some(end) = written.len().checked_sub(self.right.0) else { return };
        let Some(now) = written.get(self.left.0..end) else { return };
        if now.len() > MAX_BYTES
            || self.left != Edge::of(&written[..self.left.0])
            || self.right != Edge::of(&written[end..])
        {
            return;
        }
        self.expected = Edge::of(now);
        let changes = revision::replacements(&self.original, now, lexicon);
        for i in 0..self.turns.len() {
            let end = self.turns.get(i + 1).map_or(self.original.len(), |t| t.start);
            let turn = &mut self.turns[i];
            let edits: Vec<_> = changes
                .iter()
                .filter(|e| e.offset >= turn.start && e.offset + e.original.len() <= end)
                .map(|e| Replacement { offset: e.offset - turn.start, ..e.clone() })
                .collect();
            if !edits.is_empty() || turn.proposed {
                turn.proposed = !edits.is_empty();
                output.push(Review { turn: turn.id, submitted, edits });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adhere_to_one_bounded_protocol_line_and_original_byte_offsets() {
        let line = "review\t12\tsent\t3\tblue dock\tBlueDoc\t15\t万\t问";
        let review = Review::read(line).unwrap();
        assert_eq!(review.message(), Some(format!("{line}\n")));
        assert_eq!(review.apply("开blue dock千万").unwrap(), "开BlueDoc千问");
        assert!(review.apply("开blue dock千问").is_none());
        assert!(review.apply("a开blue dock千万").is_none());
        for bad in [
            "review\t0\tsent\t0\told\tnew",
            "review\t1\tnow\t0\told\tnew",
            "review\t1\tnext\t0\told",
            "review\t1\tnext\t0\told\tnew\nstart",
            "review\t1\tnext\t0\told\tnew\t1\told\tnew",
            "review\t1\tsent\t0\told\tfile_name",
            "review\t1\tsent\t0\told\t123456",
            "review\t1\tsent\t4096\told\tnew",
            "review\t1\tsent\t0\t四\t五",
            "review\t1\tsent\t0\told\tnew\t3\told\tnew\t6\told\tnew\t9\told\tnew\t12\told\tnew",
        ] {
            assert!(Review::read(bad).is_none());
        }
    }
}
