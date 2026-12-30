//! What was changed in a dictation before it was sent, and what that teaches.
//!
//! Somebody said "kotovox", "code box" was written, and they fixed it. The next time, the same
//! sound should become "kotovox" at once. Nobody has to keep a list for that. Comparing the
//! dictation with the text that was sent is enough.
//!
//! Most changes have nothing to do with hearing: people change their minds, and 今天 becomes 明天.
//! So only words that sound alike count. And when both are very common, such as 他的 and 她的, or
//! "right" and "write", the change says something about one sentence but nothing about the next.

use crate::latin::{self, LatinWords};
use crate::lexicon::Lexicon;
use crate::review::{MAX_EDITS, Replacement};
use crate::sound::{self, Readings};
use std::ops::Range;

/// Only this many words and characters are compared, counted from the end.
const DICTATED: usize = 256;
const WRITTEN: usize = 768;
/// The longest part that can be one mistake, in words and characters.
const PART: usize = 8;
/// The longest Chinese word to look for around a change.
const WORD: usize = 5;
/// How different two parts may sound, as a share of their length. Pairs that people change on
/// purpose start at about 0.3, see docs/benchmarks.md.
const ALIKE: f32 = 0.6;
/// Up to here it was misheard, without much doubt.
const SURE: f32 = 0.25;
/// At about this distance deliberate changes start to overlap with
/// mishearings. An unchanged neighbour must never hide a larger edit.
const BORDERLINE: f32 = 0.3;
/// What it costs to leave a sound unexplained. Less than to explain it by one that is missing.
const LEFT_OVER: f32 = 0.3;
/// The same for characters. Speech is written character by character, so mistakes are close.
const ALIKE_HAN: f32 = 0.35;
/// Words from this frequency on are among the most common one percent, and characters among the
/// first three hundred. Of two such words that sound alike, the sentence decides which it is.
const COMMON_WORD: f32 = 12.8;
const COMMON_CHARACTER: f32 = 13.7;

/// A short-lived correction for an entire two-character utterance in one field.
/// It is never a name, a pronunciation template or a substring replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WholeWord {
    pub(crate) heard: Box<str>,
    pub(crate) meant: Box<str>,
}

impl WholeWord {
    fn bare(text: &str) -> &str {
        text.strip_suffix(['。', '！', '？', '.', '!', '?']).unwrap_or(text)
    }

    pub(crate) fn parse(heard: &str, meant: &str) -> Option<Self> {
        // Exactly two characters in the supported three-byte Han ranges.
        let pair =
            |s: &str| s.len() == 6 && s.chars().all(|c| crate::topic::han(c) && !crate::measure::numeric(c));
        if !pair(heard)
            || !pair(meant)
            || heard.chars().zip(meant.chars()).filter(|(a, b)| a != b).count() != 1
        {
            return None;
        }
        Some(Self { heard: heard.into(), meant: meant.into() })
    }

    pub(crate) fn submitted(old: &str, now: &str, lexicon: &Lexicon) -> Option<Self> {
        let word = Self::parse(Self::bare(old), Self::bare(now))?;
        word.likely(lexicon).then_some(word)
    }

    /// Two common characters alone are weak evidence. Require a known, uncommon
    /// word becoming a frequent one, and a close but distinct pronunciation.
    pub fn likely(&self, lexicon: &Lexicon) -> bool {
        let common = |s: &str, threshold| lexicon.frequency(s).is_some_and(|f| f >= threshold);
        if !lexicon.frequency(&self.heard).is_some_and(|f| f < COMMON_WORD)
            || !common(&self.meant, COMMON_WORD)
        {
            return false;
        }
        let Some((a, b)) = self.heard.chars().zip(self.meant.chars()).find(|(a, b)| a != b) else {
            return false;
        };
        if ![a, b].iter().all(|c| common(&c.to_string(), COMMON_CHARACTER)) {
            return false;
        }
        let readings = Readings::within(lexicon, &[&self.heard, &self.meant]);
        let (Some(x), Some(y)) = (readings.get(a), readings.get(b)) else { return false };
        let limit = ALIKE_HAN * x.len().max(y.len()) as f32;
        sound::distance(x, y, limit).is_some_and(|d| d > 0.)
    }

    pub(crate) fn matches(&self, text: &str) -> bool {
        Self::bare(text) == self.heard.as_ref()
    }

    /// Preserve the decoder's punctuation and leave longer sentences intact.
    pub fn apply(&self, text: &mut String) {
        if self.matches(text) {
            text.replace_range(..self.heard.len(), &self.meant);
        }
    }
}

/// A Chinese character, or a word in letters with everything that is attached to it.
#[derive(Clone, Copy, Debug)]
struct Unit<'a> {
    text: &'a str,
    at: usize,
}

impl Unit<'_> {
    fn is_han(&self) -> bool {
        self.text.starts_with(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
    }
    fn is_word(&self) -> bool {
        latin::acceptable(self.text)
    }
    fn end(&self) -> usize {
        self.at + self.text.len()
    }
}

/// Splits text into parts that can be compared. Marks and spaces do not count. Addresses, paths
/// and identifiers stay in one piece, so that no part of them is ever taken for a word.
fn units(text: &str) -> Vec<Unit<'_>> {
    let mut all = Vec::new();
    let joined = |c: char| c.is_ascii_graphic() && !",;!?()[]{}<>|\"`".contains(c);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let at = text.len() - rest.len();
        let length = rest.find(|c| !joined(c)).unwrap_or(rest.len());
        if length > 0 {
            let word = rest[..length].trim_end_matches(['.', ':', '\'', '-']);
            if word.contains(|c: char| c.is_ascii_alphanumeric()) {
                all.push(Unit { text: word, at });
            }
            rest = &rest[length..];
        } else {
            if c.is_alphanumeric() {
                all.push(Unit { text: &rest[..c.len_utf8()], at });
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    all
}

/// Units as one text, with spaces between words only.
fn join(units: &[Unit<'_>]) -> String {
    let mut out = String::new();
    for unit in units {
        if !unit.is_han() && out.ends_with(|c: char| c.is_ascii()) {
            out.push(' ');
        }
        out.push_str(unit.text);
    }
    out
}

/// A form that can be searched for in another one without hitting parts of words.
pub(crate) fn searchable(text: &str) -> String {
    let words: Vec<_> = units(text).iter().map(|u| u.text).collect();
    format!(" {} ", words.join(" "))
}

/// A part that was heard as something else.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Change {
    /// Byte offset in the confirmed field, before the replacement.
    pub at: usize,
    /// Byte offset in the dictation that was compared to this field.
    spoken_at: usize,
    pub heard: String,
    pub meant: String,
    /// How different the two sound.
    pub difference: f32,
}

impl Change {
    /// Otherwise the user may have changed their mind.
    pub fn is_sure(&self) -> bool {
        self.difference <= SURE
    }

    /// Repeated words need an exact alignment. Match the entire submitted
    /// turn, allowing only the one replacement and unrelated text outside it.
    pub(crate) fn feedback(
        &self,
        turn: u64,
        dictated: &str,
        written: &str,
        anchored: bool,
    ) -> Option<crate::dictation::Feedback> {
        if dictated.len() > crate::dictation::MAX_TRACE_BYTES {
            return None;
        }
        let lower = dictated.to_ascii_lowercase();
        let word = self.heard.to_ascii_lowercase();
        let offset = if lower.find(&word) != lower.rfind(&word) {
            if !anchored || written.contains(dictated) {
                return None;
            }
            let (prefix, rest) = dictated.split_at_checked(self.spoken_at)?;
            let suffix = rest.strip_prefix(&self.heard)?;
            let start = self.at.checked_sub(prefix.len())?;
            let edited = written.get(start..self.at + self.meant.len() + suffix.len())?;
            if edited.strip_prefix(prefix)?.strip_prefix(&self.meant)? != suffix
                || written.find(edited) != written.rfind(edited)
            {
                return None;
            }
            Some(self.spoken_at)
        } else {
            None
        };
        Some(crate::dictation::Feedback {
            turn,
            heard: self.heard.clone(),
            meant: self.meant.clone(),
            offset,
        })
    }
}

/// A dictation compared with what became of it.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Revision {
    pub changes: Vec<Change>,
    /// Stretches that were left as they had been heard, see [`searchable`].
    pub kept: Vec<String>,
    /// The dictation as it reads now.
    pub text: String,
}

impl Revision {
    /// Finds the dictation in what was written. Text around it does no harm.
    pub fn new(dictated: &str, written: &str, lexicon: &Lexicon, latin: &LatinWords) -> Self {
        let (all_old, all_now) = (units(dictated), units(written));
        let old = &all_old[all_old.len().saturating_sub(DICTATED)..];
        let now = &all_now[all_now.len().saturating_sub(WRITTEN)..];
        let kept = kept(old, now);
        let mut revision = Self { text: dictated.into(), ..Self::default() };
        let mut region: Option<Range<usize>> = None;
        for run in kept.chunk_by(|a, b| (a.0 + 1, a.1 + 1) == *b) {
            let words: Vec<_> = run.iter().map(|k| old[k.0].text).collect();
            revision.kept.push(format!(" {} ", words.join(" ")));
        }
        let parts = parts(&kept, old.len(), now.len());
        if parts.is_empty() {
            return revision;
        }
        let texts = [dictated, written];
        let compared = Compared {
            old,
            now,
            texts,
            readings: Readings::within(lexicon, &texts),
            dictionary: lexicon,
            latin,
        };
        for part in parts {
            if let Some((change, span)) = compared.explain(&part) {
                revision.changes.push(change);
                region = Some(region.map_or(span.clone(), |r| r.start.min(span.start)..r.end.max(span.end)));
            }
        }
        if let Some(mut region) = region {
            if let (Some(first), Some(last)) = (kept.first(), kept.last()) {
                region = region.start.min(first.1)..region.end.max(last.1 + 1);
            }
            revision.text = written[now[region.start].at..now[region.end - 1].end()].into();
        }
        revision
    }
}

impl crate::review::Review {
    /// Recover the larger phrase that a single submitted edit could teach.
    /// For offline counts only. No enrollment or lookup in user memory.
    pub fn expanded_pair(
        &self,
        original: &str,
        lexicon: &Lexicon,
        latin: &LatinWords,
    ) -> Option<(String, String)> {
        let [edit] = self.edits.as_slice() else { return None };
        if !self.submitted {
            return None;
        }
        let submitted = self.apply(original)?;
        let revision = Revision::new(original, &submitted, lexicon, latin);
        let [change] = revision.changes.as_slice() else { return None };
        let start = change.spoken_at;
        // The same spelling may occur elsewhere. Check the original bytes
        // on both sides, including the unchanged part of the phrase.
        if change.difference <= 0.
            || start != change.at
            || change.heard.len() <= edit.original.len()
            || edit.offset < start
            || edit.offset + edit.original.len() > start + change.heard.len()
        {
            return None;
        }
        let (prefix, rest) = original.split_at_checked(start)?;
        let suffix = rest.strip_prefix(&change.heard)?;
        let target = submitted.strip_prefix(prefix)?.strip_suffix(suffix)?;
        (target == change.meant).then(|| (change.heard.clone(), change.meant.clone()))
    }
}

/// Which units stayed the same, as pairs of positions.
fn kept(old: &[Unit<'_>], now: &[Unit<'_>]) -> Vec<(usize, usize)> {
    // Every word that stayed is a sign of being in the right place. Words may have been added in
    // between, but not a whole paragraph.
    const SAME: i32 = 20;
    const REMOVED: i32 = -5;
    const ADDED: i32 = -3;
    let width = now.len() + 1;
    // The dictation can begin anywhere, so skipping text before and after it is free.
    let mut score = vec![0i32; (old.len() + 1) * width];
    let step = |i: usize, j: usize| if old[i].text == now[j].text { SAME } else { REMOVED };
    for i in 1..=old.len() {
        score[i * width] = i as i32 * REMOVED;
        for j in 1..width {
            let (here, above) = (i * width + j, (i - 1) * width + j);
            let changed = score[above - 1] + step(i - 1, j - 1);
            score[here] = changed.max(score[above] + REMOVED).max(score[here - 1] + ADDED);
        }
    }
    let mut i = old.len();
    let mut j = (0..width).max_by_key(|j| score[i * width + j]).unwrap_or(0);
    let mut pairs = Vec::new();
    while i > 0 && j > 0 {
        let (here, above) = (i * width + j, (i - 1) * width + j);
        if score[here] == score[above - 1] + step(i - 1, j - 1) {
            (i, j) = (i - 1, j - 1);
            if old[i].text == now[j].text {
                pairs.push((i, j));
            }
        } else if score[here] == score[above] + REMOVED {
            i -= 1;
        } else {
            j -= 1;
        }
    }
    pairs.reverse();
    pairs
}

/// A replay candidate describes the whole substituted phrase, even when only
/// one syllable would qualify as a permanent correction. Insertions, deletions
/// and punctuation are not evidence for a different pronunciation.
pub(crate) fn replacements(old_text: &str, text: &str, lexicon: &Lexicon) -> Vec<Replacement> {
    if old_text == text || text.is_empty() || text.contains(char::is_control) {
        return Vec::new();
    }
    let (old, now) = (units(old_text), units(text));
    let same = |(a, b): &(&Unit<'_>, &Unit<'_>)| a.text == b.text;
    let prefix = old.iter().zip(&now).take_while(same).count();
    let suffix = old[prefix..].iter().rev().zip(now[prefix..].iter().rev()).take_while(same).count();
    let (a, b) = (&old[prefix..old.len() - suffix], &now[prefix..now.len() - suffix]);
    if a.is_empty() || b.is_empty() || a.len().max(b.len()) > DICTATED {
        return Vec::new();
    }
    let anchors = kept(a, b);
    let matched = prefix + suffix + anchors.len();
    let mut edits = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (x, y) in anchors.into_iter().chain([(a.len(), b.len())]) {
        if (1..=PART).contains(&(x - i)) && (1..=PART).contains(&(y - j)) {
            let offset = a[i].at;
            let original = &old_text[offset..a[x - 1].end()];
            let replacement = &text[b[j].at..b[y - 1].end()];
            let e = Replacement { offset, original: original.into(), replacement: replacement.into() };
            if e.valid() {
                edits.push(e);
            }
        }
        (i, j) = (x + 1, y + 1);
    }
    // Many replacements at once often mean that the user rewrote the sentence.
    if edits.is_empty() || edits.len() > MAX_EDITS {
        return Vec::new();
    }
    let readings = Readings::within(lexicon, &[old_text, text]);
    edits.retain(|e| {
        let old = &e.original;
        let new = &e.replacement;
        if crate::measure::valid(new) {
            return true; // Replacement::valid already checked the unit and value.
        }
        // A word cut short by backspace can be phonetically very close.
        // The rest may also be outside a client's surrounding-text window.
        if old.is_ascii() && new.is_ascii() {
            let left = old.replace(' ', "").to_ascii_lowercase();
            let right = new.replace(' ', "").to_ascii_lowercase();
            if left.len() > right.len() && (left.starts_with(&right) || left.ends_with(&right)) {
                return false;
            }
        }
        if [old, new].iter().any(|s| s.chars().any(|c| !c.is_ascii() && readings.get(c).is_none())) {
            return false;
        }
        let left = readings.sounds(old);
        let right = readings.sounds(new);
        if left.is_empty() || right.is_empty() {
            return false;
        }
        // A nearby word typed after a correction is not part of the correction.
        // Skip an ambiguous phrase if a shorter prefix or suffix already matches.
        if let (Some((prefix, _)), Some((_, suffix))) = (new.rsplit_once(' '), new.split_once(' '))
            && [prefix, suffix].iter().any(|part| {
                let sounds = readings.sounds(part);
                let limit = ALIKE_HAN * left.len().max(sounds.len()) as f32;
                sound::distance(&left, &sounds, limit).is_some()
            })
        {
            return false;
        }
        // A common syllable inside a short, well-anchored change can be
        // enough to warrant review, never to rewrite subsequent utterances.
        let phrase = |s: &str| (2..=4).contains(&s.chars().count()) && !s.is_ascii();
        let shared = matched >= 3
            && phrase(old)
            && phrase(new)
            && old.chars().any(|c| {
                readings.get(c).is_some_and(|sound| new.chars().any(|d| readings.get(d) == Some(sound)))
            });
        let tolerance = if shared { ALIKE } else { ALIKE_HAN };
        sound::distance(&left, &right, tolerance * left.len().max(right.len()) as f32).is_some()
    });
    edits
}

/// One part that differs. An open side has no end in the text, because something else follows.
#[derive(Debug, PartialEq)]
struct Part {
    old: Range<usize>,
    now: Range<usize>,
    open: [bool; 2],
}

fn parts(kept: &[(usize, usize)], old: usize, now: usize) -> Vec<Part> {
    let (Some(first), Some(last)) = (kept.first(), kept.last()) else {
        // Nothing is left of it. That only tells us something when there is nothing else.
        let part = Part { old: 0..old, now: 0..now, open: [false; 2] };
        return if old > 0 && (1..=PART).contains(&now) { vec![part] } else { Vec::new() };
    };
    let start = Part { old: 0..first.0, now: first.1.saturating_sub(PART)..first.1, open: [true, false] };
    let end = Part { old: last.0 + 1..old, now: last.1 + 1..now.min(last.1 + 1 + PART), open: [false, true] };
    let between =
        kept.windows(2).map(|k| Part { old: k[0].0 + 1..k[1].0, now: k[0].1 + 1..k[1].1, open: [false; 2] });
    let all = std::iter::once(start).chain(between).chain([end]);
    all.filter(|p| (1..=PART).contains(&p.old.len()) && (1..=PART).contains(&p.now.len())).collect()
}

struct Compared<'a> {
    old: &'a [Unit<'a>],
    now: &'a [Unit<'a>],
    texts: [&'a str; 2],
    readings: Readings,
    dictionary: &'a Lexicon,
    latin: &'a LatinWords,
}

impl Compared<'_> {
    /// The stretches of both texts that sound most alike. What is left over was removed or added.
    fn closest(&self, part: &Part) -> Option<(f32, Range<usize>, Range<usize>)> {
        let sounds = |unit: &Unit<'_>| self.readings.sounds(unit.text);
        let heard: Vec<_> = self.old[part.old.clone()].iter().map(sounds).collect();
        let meant: Vec<_> = self.now[part.now.clone()].iter().map(sounds).collect();
        let total = |sounds: &[Vec<u8>]| sounds.iter().map(Vec::len).sum::<usize>();
        let spans = |sounds: &[Vec<u8>]| {
            let count = sounds.len();
            let all = (1..=count).rev().flat_map(move |n| (0..=count - n).map(move |at| at..at + n));
            let spoken = all.filter(|r| sounds[r.clone()].iter().all(|s| !s.is_empty()));
            spoken.map(|r| (r.clone(), sounds[r].concat())).collect::<Vec<_>>()
        };
        let hearings = spans(&heard);
        let mut best: Option<(f32, f32, Range<usize>, Range<usize>)> = None;
        for (m, right) in spans(&meant) {
            let units = &self.now[part.now.start + m.start..part.now.start + m.end];
            let attached = !(part.open[0] && m.end < meant.len() || part.open[1] && m.start > 0);
            if !attached || !(units.iter().all(Unit::is_han) || units.iter().all(Unit::is_word)) {
                continue;
            }
            // Beyond an open side is other text, which needs no explanation.
            let added = if part.open.contains(&true) { 0 } else { total(&meant) - right.len() };
            for (h, left) in &hearings {
                let unexplained = LEFT_OVER * (total(&heard) - left.len() + added) as f32;
                let length = left.len().max(right.len()) as f32;
                let limit = best.as_ref().map_or(f32::MAX, |b| b.0 - unexplained).min(ALIKE * length);
                if limit < 0.0 {
                    continue;
                }
                if let Some(d) = sound::distance(left, &right, limit)
                    && best.as_ref().is_none_or(|b| d + unexplained < b.0)
                {
                    best = Some((d + unexplained, d / length, h.clone(), m.clone()));
                }
            }
        }
        let shift = |r: Range<usize>, by: usize| r.start + by..r.end + by;
        best.map(|(_, d, h, m)| (d, shift(h, part.old.start), shift(m, part.now.start)))
    }

    /// The change in one part, and where it is in the text.
    fn explain(&self, part: &Part) -> Option<(Change, Range<usize>)> {
        let (difference, heard, span) = self.closest(part)?;
        // Some clients expose only a prefix, or report a deletion halfway through
        // replacing a name. Never teach the next utterance that the stub is a word.
        if span.end == self.now.len() && self.now[span.end - 1].is_word() {
            let ended_early = heard.end < part.old.end && self.old[heard.end].is_word();
            let stub = self.old[heard.clone()].iter().all(Unit::is_word) && {
                let original = join(&self.old[heard.clone()]).to_ascii_lowercase().replace(' ', "");
                let edited = join(&self.now[span.clone()]).to_ascii_lowercase().replace(' ', "");
                original.len() > edited.len() && original.starts_with(&edited)
            };
            if ended_early || stub {
                return None;
            }
        }
        let (old, now) = if self.now[span.start].is_han() {
            let characters = self.old[heard.clone()].iter().all(Unit::is_han);
            if characters && difference > ALIKE_HAN {
                return None;
            }
            self.chinese_word(&heard, &span)?
        } else {
            let ordinary = |units: &[Unit<'_>]| matches!(units, [word] if word.is_word() && !self.latin.likely_name(word.text));
            let pair = self.phrase(&heard, &span);
            // Ordinary homophones only carry information inside an intact phrase.
            if ordinary(&self.old[heard.clone()]) && ordinary(&self.now[span.clone()]) && pair.0.len() == 1 {
                return None;
            }
            pair
        };
        let mut change = Change {
            at: self.now[now.start].at,
            spoken_at: self.old[old.start].at,
            heard: join(&self.old[old]),
            meant: join(&self.now[now.clone()]),
            difference,
        };
        // A changed word can sit just outside the one-edit threshold.
        // Recheck the complete phrase only if the edit covered exactly
        // one word and both target words are independently technical.
        if difference > SURE
            && difference < BORDERLINE
            && heard == part.old
            && span == part.now
            && heard.len() == 1
            && span.len() == 1
            && now.len() == 2
            && self.now[now].iter().all(|u| self.latin.is_technical(u.text))
        {
            let left = self.readings.sounds(&change.heard);
            let right = self.readings.sounds(&change.meant);
            let length = left.len().max(right.len()) as f32;
            if let Some(d) = sound::distance(&left, &right, SURE * length) {
                change.difference = d / length;
            }
        }
        Some((change, span))
    }

    /// Widens the change of a character to a word. 游 for 浏 means little, and 游览 for 浏览 may be
    /// right, but 游览器 for 浏览器 can only be a mistake.
    fn chinese_word(&self, old: &Range<usize>, now: &Range<usize>) -> Option<(Range<usize>, Range<usize>)> {
        let frequency = |units: &[Unit<'_>]| self.dictionary.frequency(&join(units));
        let common = |units: &[Unit<'_>]| frequency(units).is_some_and(|f| f >= COMMON_CHARACTER);
        // A one-character edit can complete a short name missing from the
        // standalone dictionary. Never teach the changed character in isolation.
        if old.len() == 1 && now.len() == 1 {
            for (left, right) in [(1, 0), (0, 1)] {
                let Some(pair) = self.widen(old, now, left, right) else { continue };
                let original = &self.old[pair.0.clone()];
                let corrected = join(&self.now[pair.1.clone()]);
                if frequency(original).is_some() && self.dictionary.short_name(&corrected) {
                    return Some(pair);
                }
            }
        }
        if old.len() == 1
            && now.len() == 1
            && common(&self.old[old.clone()])
            && common(&self.now[now.clone()])
        {
            return None;
        }
        let mut shortest = None;
        for length in now.len().max(2)..=WORD.max(now.len()) {
            let more = length - now.len();
            let widened = (0..=more).filter_map(|left| self.widen(old, now, left, more - left));
            let words = widened.filter_map(|w| {
                let meant = frequency(&self.now[w.1.clone()])?;
                Some((frequency(&self.old[w.0.clone()]), meant, w))
            });
            // A neighbour can make the wrong split look like a novel
            // mishearing. Prefer the split that keeps a common word intact.
            // Only compare boundaries when two dictionary words compete.
            let found = words.max_by(|(old_a, freq_a, (_, span_a)), (old_b, freq_b, (_, span_b))| {
                self.keeps_neighbour(old, now, span_a)
                    .cmp(&self.keeps_neighbour(old, now, span_b))
                    .then_with(|| old_a.is_none().cmp(&old_b.is_none()))
                    .then_with(|| freq_a.total_cmp(freq_b))
            });
            match found {
                Some((None, _, word)) => return Some(word),
                Some((Some(heard), meant, word)) if shortest.is_none() => {
                    if heard.min(meant) >= COMMON_WORD {
                        return None;
                    }
                    shortest = Some(word);
                }
                _ => {}
            }
        }
        // Without any word, it is a name, or newer than the dictionary.
        shortest.or_else(|| (now.len() > 1).then(|| (old.clone(), now.clone())))
    }

    fn keeps_neighbour(&self, old: &Range<usize>, now: &Range<usize>, word: &Range<usize>) -> bool {
        if old.len() != 1 || now.len() != 1 || word.len() != 2 {
            return false;
        }
        // For 公司基房 → 公司机房, learning 司基 → 司机 would split 公司.
        // Widen checks adjacency and unchanged text on both sides of the edit.
        let left = word.start == now.start;
        let (l, r) = if left { (2, 0) } else { (0, 2) };
        let Some((_, span)) = self.widen(old, now, l, r) else { return false };
        let adjacent = if left { span.start..now.start } else { now.end..span.end };
        self.dictionary.frequency(&join(&self.now[adjacent])).is_some_and(|f| f >= COMMON_WORD)
    }

    /// An ordinary word is only misheard in its company: "cloud" is usually meant, but not in
    /// "cloud code".
    fn phrase(&self, old: &Range<usize>, now: &Range<usize>) -> (Range<usize>, Range<usize>) {
        // A change in capitalization identifies the spelling on its own.
        // Widening it would also teach an unchanged neighbouring word.
        let case_only = old.len() == 1
            && now.len() == 1
            && self.old[old.start].text.eq_ignore_ascii_case(self.now[now.start].text);
        let alone = old.len() == 1 && !case_only && self.latin.contains(self.old[old.start].text);
        let word = |w: &(Range<usize>, Range<usize>)| self.now[w.1.clone()].iter().all(Unit::is_word);
        let wider = |left, right| self.widen(old, now, left, right).filter(word);
        alone.then(|| wider(0, 1).or_else(|| wider(1, 0))).flatten().unwrap_or((old.clone(), now.clone()))
    }

    /// Adds unchanged neighbours, if they are there and nothing separates them.
    fn widen(
        &self,
        old: &Range<usize>,
        now: &Range<usize>,
        left: usize,
        right: usize,
    ) -> Option<(Range<usize>, Range<usize>)> {
        let old = old.start.checked_sub(left)?..old.end + right;
        let now = now.start.checked_sub(left)?..now.end + right;
        let (a, b) = (self.old.get(old.clone())?, self.now.get(now.clone())?);
        let same = |a: &[Unit<'_>], b: &[Unit<'_>]| a.iter().zip(b).all(|(a, b)| a.text == b.text);
        let adjacent = |units: &[Unit<'_>], text: &str| {
            units.windows(2).all(|w| {
                let gap = &text[w[0].end()..w[1].at];
                gap.is_empty() || (!w[1].is_han() && gap == " ")
            })
        };
        (same(&a[..left], &b[..left])
            && same(&a[a.len() - right..], &b[b.len() - right..])
            && adjacent(a, self.texts[0])
            && adjacent(b, self.texts[1]))
        .then_some((old, now))
    }
}

impl Lexicon {
    pub(crate) fn topic_word(&self, word: &str) -> bool {
        self.frequency(word).map_or_else(|| self.short_name(word), |freq| freq < COMMON_WORD)
    }

    fn short_name(&self, word: &str) -> bool {
        word.chars().count() == 2 && self.short_names().iter().any(|(name, _)| name == word)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexicon::Builder;

    fn lexicon() -> Lexicon {
        let dir = crate::tests::workdir();
        let path = dir.join("revision.kvd");
        let mut b = Builder::default();
        // One entry per line: text, reading, frequency.
        let entries = "游 you 5|浏 liu 5|览 lan 5|器 qi 5|他 ta 9000000|她 ta 9000000|的 de 9000000|今 jin 5\
            |明 ming 5|天 tian 5|重 zhong 5|重 chong 9|启 qi 5|起 qi 5|现 xian 5|线 xian 5|程 cheng 5\
            |成 cheng 5|王 wang 5|汪 wang 5|小 xiao 5|晓 xiao 5|米 mi 5|诺 nuo 5|斯 si 5|看 kan 5|吧 ba 5\
            |那 na 5|个 ge 5|我 wo 5|手 shou 5|机 ji 5|在 zai 9000000|再 zai 9000000|试 shi 5\
            |公 gong 5|司 si 5|技 ji 5|能 neng 5|源 yuan 5|基 ji 5|房 fang 5|测 ce 5\
            |公司 gong.si 900000|司机 si.ji 17000|技能 ji.neng 9000|机能 ji.neng 90000\
            |能源 neng.yuan 900000|机房 ji.fang 5000|机能测试 ji.neng.ce.shi 900\
            |浏览 liu.lan 900000|浏览器 liu.lan.qi 9000|游览 you.lan 200000|手机浏览器 shou.ji.liu.lan.qi 900\
            |他的 ta.de 900000|她的 ta.de 900000|今天 jin.tian 900000|明天 ming.tian 900000\
            |重启 chong.qi 900|现成 xian.cheng 9000|线程 xian.cheng 9000|再试 zai.shi 900";
        for entry in entries.split('|') {
            let mut fields = entry.trim().split(' ');
            let mut field = || fields.next().unwrap();
            let (text, reading, frequency) = (field(), field().replace('.', " "), field().parse().unwrap());
            b.add(text, &reading, frequency);
        }
        b.write(&path).unwrap();
        let lexicon = Lexicon::open(&path).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        lexicon
    }

    fn revise(dictated: &str, written: &str) -> Revision {
        let latin = LatinWords::parse("cloud\ncode\nbox\nview\nnew\nweb\nvibe\ncoding\n");
        Revision::new(dictated, written, &lexicon(), &latin)
    }
    fn learned(dictated: &str, written: &str) -> Vec<(String, String, bool)> {
        let changes = revise(dictated, written).changes;
        changes.into_iter().map(|c| (c.heard.clone(), c.meant.clone(), c.is_sure())).collect()
    }
    fn one(heard: &str, meant: &str, sure: bool) -> Vec<(String, String, bool)> {
        vec![(heard.into(), meant.into(), sure)]
    }

    #[test]
    fn names_are_learned_with_what_was_heard() {
        assert_eq!(
            learned("打开code box这个项目。", "打开kotovox这个项目。"),
            one("code box", "kotovox", true)
        );
        assert_eq!(
            learned("打开 code box 项目", "先打开 kotovox 项目，再说"),
            one("code box", "kotovox", true)
        );
        assert_eq!(learned("用米诺斯检查一下", "用Minos检查一下"), one("米诺斯", "Minos", true));
        // At the end, the name can be followed by new text.
        assert_eq!(learned("打开code box", "打开kotovox然后重启"), one("code box", "kotovox", true));
        assert_eq!(learned("code box很好用", "我觉得kotovox很好用"), one("code box", "kotovox", true));
        // Less alike, so once is not enough.
        assert_eq!(learned("打开Nero的配置", "打开niri的配置"), one("Nero", "niri", false));
        // Something else was added or removed next to it.
        assert_eq!(learned("让code box看看吧", "让kotovox"), one("code box", "kotovox", true));
        assert_eq!(learned("打开那个code box项目", "打开我的kotovox项目"), one("code box", "kotovox", true));
        // Nothing but this word is there.
        assert_eq!(learned("code box。", "kotovox"), one("code box", "kotovox", true));
        assert_eq!(learned("code box。", "a b c d e f g h kotovox"), []);
    }

    #[test]
    fn an_ordinary_word_is_only_wrong_in_its_company() {
        assert!(learned("用web开发", "用vibe开发").is_empty());
        assert!(learned("用web，coding开发", "用vibe，coding开发").is_empty());
        assert!(learned("用web,coding开发", "用vibe,coding开发").is_empty());
        assert!(learned("用web coding开发", "用vibe|coding开发").is_empty());
        assert_eq!(
            learned("用web coding开发", "用vibe coding开发").first().map(|p| (&*p.0, &*p.1)),
            Some(("web coding", "vibe coding"))
        );
        assert_eq!(learned("让cloud code看看", "让claude code看看"), one("cloud code", "claude code", true));
        assert_eq!(learned("让cloud code看看", "让Claude Code看看"), one("cloud code", "Claude Code", true));
        assert_eq!(learned("让cloud，code看看", "让claude，code看看"), one("cloud", "claude", true));
    }

    #[test]
    fn only_an_intact_technical_pair_can_promote_a_borderline_edit() {
        let lexicon = lexicon();
        let mut latin = LatinWords::parse("web\nvibe\t1\ncoding\t1\nterm\nmix\nnew\t1\n");
        latin.add_personal("term");
        let single = |old: &str, new: &str| {
            let revision = Revision::new(old, new, &lexicon, &latin);
            let [edit] = revision.changes.as_slice() else { panic!("expected one edit") };
            (edit.heard.clone(), edit.meant.clone(), edit.is_sure())
        };
        let (a, b, sure) = single("用web coding开发", "用vibe coding开发");
        assert_eq!((a.as_str(), b.as_str(), sure), ("web coding", "vibe coding", true));
        assert!(single("coding web", "coding Vibe").2);
        assert!(!single("web", "vibe").2);
        assert!(!single("web term", "vibe term").2);
        assert!(!single("web coding", "new vibe coding").2);
        assert!(!learned("web coding", "vibe coding")[0].2);
        let distant = Revision::new("mix coding", "new coding", &lexicon, &latin);
        assert!(!distant.changes.iter().any(Change::is_sure));
    }

    #[test]
    fn offline_expansion_requires_the_same_submitted_edit_at_the_same_position() {
        let lexicon = lexicon();
        let latin = LatinWords::parse("web\nvibe\t1\ncoding\t1\n");
        let mut review = crate::review::Review {
            turn: 1,
            submitted: true,
            edits: vec![Replacement { offset: 0, original: "web".into(), replacement: "vibe".into() }],
        };
        let pair = |r: &crate::review::Review, text: &str| r.expanded_pair(text, &lexicon, &latin);
        assert_eq!(pair(&review, "web coding。"), Some(("web coding".into(), "vibe coding".into())));
        for other in ["web", "web，coding", "web  coding", "其他web coding", "web开发"] {
            assert_eq!(pair(&review, other), None, "{other}");
        }
        review.edits[0].offset = 7;
        assert_eq!(pair(&review, "coding web"), Some(("coding web".into(), "coding vibe".into())));
        review.submitted = false;
        assert!(pair(&review, "coding web").is_none());
        review.submitted = true;
        review.edits[0].offset = 0;
        review.edits.push(Replacement { offset: 11, original: "web".into(), replacement: "vibe".into() });
        assert!(pair(&review, "web coding web coding").is_none());
        // The word can be extended by the dictionary despite a single
        // changed character. A homophone cannot teach an acoustic template.
        review.edits = vec![Replacement { offset: 3, original: "起".into(), replacement: "启".into() }];
        assert!(pair(&review, "重起").is_none());
    }

    #[test]
    fn characters_are_learned_as_words() {
        assert_eq!(learned("手机游览器不好用", "手机浏览器不好用"), one("游览器", "浏览器", true));
        assert_eq!(learned("马上重起", "马上重启吧"), one("重起", "重启", true));
        assert_eq!(learned("开一个现成", "开一个线程"), one("现成", "线程", true));
        assert_eq!(learned("问王小明", "问汪晓明"), one("王小", "汪晓", true));
        // There is no word around the change.
        assert_eq!(learned("我王了", "我汪了"), []);
    }

    #[test]
    fn a_one_character_correction_preserves_an_unchanged_neighbour() {
        let result = revise("公司技能", "公司机能");
        assert_eq!(result.changes.len(), 1);
        let edit = &result.changes[0];
        assert_eq!((&*edit.heard, &*edit.meant), ("技能", "机能"));
        assert_eq!(edit.at, "公司".len());
        assert_eq!(learned("公司基房", "公司机房"), one("基房", "机房", true));
        assert_eq!(learned("司基能源", "司机能源"), one("司基", "司机", true));
        assert_eq!(learned("公司技能测试", "公司机能测试"), one("技能测试", "机能测试", true));
        // No competing word or a break in the neighbour leaves the old choice alone.
        assert_eq!(learned("公司技", "公司机"), one("司技", "司机", true));
        assert_eq!(learned("公，司技能", "公，司机能"), one("司技", "司机", true));
    }

    #[test]
    fn a_change_of_mind_teaches_nothing() {
        assert_eq!(learned("今天开会", "明天开会"), []);
        assert_eq!(learned("这是他的", "这是她的"), []);
        assert_eq!(learned("在试", "再试"), []);
        assert_eq!(learned("打开new文件", "打开view文件"), []);
        assert_eq!(learned("打开code box项目", "打开项目"), []);
        assert_eq!(learned("打开项目", "打开kotovox项目"), []);
        assert_eq!(learned("打开code box项目", "打开那个文件夹的项目"), []);
        assert_eq!(learned("打开code box项目", "打开/home/kotovox/项目"), []);
        assert_eq!(learned("打开code box项目", ""), []);
        assert_eq!(learned("", "打开"), []);
    }

    #[test]
    fn a_partial_name_is_not_a_correction() {
        assert_eq!(learned("请打开 code box 这个项目。", "请打开 Koto"), []);
        assert_eq!(learned("请打开 QuenVox。", "请打开 Quen"), []);
        assert_eq!(learned("code box", "Koto"), []);
        assert_eq!(learned("请打开 code box 这个项目。", "请打开 Kotovox"), one("code box", "Kotovox", true));
    }

    #[test]
    fn several_mistakes_are_found_at_once_and_only_once() {
        let r = revise("用code box的游览器，开一个现成。", "请用kotovox的浏览器，开一个线程。好");
        let found: Vec<_> = r.changes.iter().map(|c| c.meant.as_str()).collect();
        assert_eq!(found, ["kotovox", "浏览器", "线程"]);
        assert_eq!(r.text, "用kotovox的浏览器，开一个线程");
        assert_eq!(r.kept, [" 用 ", " 的 ", " 览 器 开 一 个 "]);
        assert_eq!(revise(&r.text, "请用kotovox的浏览器，开一个线程。好").changes, []);
    }

    #[test]
    fn unchanged_text_is_reported_as_kept() {
        let r = revise("打开Code Box，看看", "然后打开Code Box，看看吧");
        assert_eq!(r.kept, [" 打 开 Code Box 看 看 "]);
        assert!(r.kept[0].contains(&searchable("Code Box")) && !r.kept[0].contains(&searchable("ode")));
        assert_eq!(r.text, "打开Code Box，看看");
    }

    #[test]
    fn long_texts_stay_cheap() {
        let long = "打开项目看看".repeat(400);
        let changed = format!("{long}用kotovox吧");
        assert_eq!(learned(&format!("{long}用code box吧"), &changed), one("code box", "kotovox", true));
    }
}
