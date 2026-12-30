//! Opt-in matching of corrected words against the current X-ASR encoder output.
//! The decoder can only use a pronunciation for a name already in its search.

use crate::Heard;
use crate::names::Name;
use crate::transducer::{STEP, Sounds};
use std::collections::VecDeque;

/// X-ASR provides one vector every 40 ms. Keep the order of the beginning, middle and end.
const WIDTH: usize = 512;
const PARTS: usize = 3;
/// Size of a quantized word template for this encoder.
pub const SIZE: usize = WIDTH * PARTS;
/// Shorter spans have too little evidence. Longer ones often include pauses or another word.
const LENGTHS: std::ops::RangeInclusive<usize> = 5..=60;
/// Keep a bounded tail even when the microphone is held for several minutes.
const WINDOWS: usize = 3;
// A repeat need not be close enough to change a decode. Reject grossly
// different observations before they can pull a good template away.
const CONSISTENT: f32 = 0.30;

/// An acoustic centroid, updated only with confirmed examples of the same correction.
#[derive(Clone)]
pub struct Template {
    steps: usize,
    vector: Vec<i8>,
    count: u16,
}

impl Template {
    /// Restore data only when its shape and magnitude match this encoder.
    pub fn from_parts(steps: usize, vector: Vec<i8>, count: u16) -> Option<Self> {
        (LENGTHS.contains(&steps)
            && vector.len() == SIZE
            && count > 0
            && vector.chunks_exact(WIDTH).all(|part| part.iter().any(|&x| x != 0)))
        .then_some(Self { steps, vector, count })
    }

    /// Duration in encoder steps, quantized bands and number of observations.
    pub fn parts(&self) -> (usize, &[i8], u16) {
        (self.steps, &self.vector, self.count)
    }

    /// Give recent corrections at least one eighth of the weight as speech habits change.
    pub fn observe(&mut self, example: &Self) -> bool {
        if !self.accepts_duration(example.steps) || self.similarity(example) < CONSISTENT {
            return false;
        }
        let n = f32::from(self.count.min(7));
        let steps = ((n * self.steps as f32 + example.steps as f32) / (n + 1.0)).round() as usize;
        let mut vector = Vec::with_capacity(SIZE);
        for (old, new) in self.vector.chunks_exact(WIDTH).zip(example.vector.chunks_exact(WIDTH)) {
            let mut sum = [0.; WIDTH];
            for ((x, y), out) in old.iter().zip(new).zip(&mut sum) {
                *out = n * f32::from(*x) + f32::from(*y);
            }
            // Restore the scale of each band. Repeated rounding of the
            // average otherwise gives noisier bands less and less influence.
            // Sparse bands can already be saturated. Preserve their direction.
            let peak = sum.iter().copied().map(f32::abs).fold(0., f32::max);
            let norm = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
            let scale = (512. / norm.max(1.)).min(127. / peak.max(1.));
            vector.extend(sum.iter().map(|x| (x * scale).round() as i8));
        }
        // Opposite observations could cancel one band and make the whole file unreadable.
        let Some(next) = Self::from_parts(steps, vector, self.count.saturating_add(1)) else {
            return false;
        };
        *self = next;
        true
    }

    fn accepts_duration(&self, steps: usize) -> bool {
        steps.max(self.steps) <= 2 * steps.min(self.steps)
    }

    fn similarity(&self, other: &Self) -> f32 {
        let mut score = 0.0;
        for (a, b) in self.vector.chunks_exact(WIDTH).zip(other.vector.chunks_exact(WIDTH)) {
            let dot = |a: &[i8], b: &[i8]| {
                a.iter().zip(b).map(|(&x, &y)| i32::from(x) * i32::from(y)).sum::<i32>() as f32
            };
            score += dot(a, b) / (dot(a, a) * dot(b, b)).max(1.0).sqrt();
        }
        score / PARTS as f32
    }
}

/// One recognition window in RAM. No PCM or audio files are needed for learning.
struct Frames(Vec<i8>);

impl Frames {
    fn new(sounds: &Sounds) -> Option<Self> {
        let n = sounds.len();
        if n < *LENGTHS.start() || sounds.raw().len() != n * WIDTH {
            return None;
        }
        let mut mean = [0.0; WIDTH];
        for frame in sounds.raw().chunks_exact(WIDTH) {
            for (x, y) in mean.iter_mut().zip(frame) {
                *x += *y;
            }
        }
        for x in &mut mean {
            *x /= n as f32;
        }
        let mut data = Vec::with_capacity(sounds.raw().len());
        for frame in sounds.raw().chunks_exact(WIDTH) {
            let mut centered = [0.0; WIDTH];
            for ((out, x), m) in centered.iter_mut().zip(frame).zip(&mean) {
                *out = *x - *m;
            }
            quantize(&centered, &mut data);
        }
        Some(Self(data))
    }

    fn len(&self) -> usize {
        self.0.len() / WIDTH
    }

    fn pool(&self, start: usize, end: usize) -> [f32; WIDTH] {
        let mut sum = [0.; WIDTH];
        for frame in self.0[start * WIDTH..end * WIDTH].chunks_exact(WIDTH) {
            for (total, &v) in sum.iter_mut().zip(frame) {
                *total += f32::from(v);
            }
        }
        sum
    }

    fn extract(&self, from: usize, steps: usize) -> Option<Template> {
        if !LENGTHS.contains(&steps) || from.checked_add(steps)? > self.len() {
            return None;
        }
        let mut vector = Vec::with_capacity(SIZE);
        for part in 0..PARTS {
            let start = from + part * steps / PARTS;
            let end = from + (part + 1) * steps / PARTS;
            quantize(&self.pool(start, end), &mut vector);
        }
        Template::from_parts(steps, vector, 1)
    }

    // A speaker can compress one syllable without speeding up the whole
    // word. Compare the same three bands with the two internal boundaries
    // shifted by at most 40 ms, or 80 ms for words of 480 ms or more.
    // The stored template and the external alignment stay unchanged.
    fn paced(&self, span: std::ops::Range<usize>, saved: &Template) -> f32 {
        const FLOOR: f32 = 0.5;
        const SHIFT_COST: f32 = 0.005;
        const MAX_SHIFT: usize = 2;
        let n = span.len();
        let radius = if n / PARTS >= 2 * MAX_SHIFT { MAX_SHIFT } else { 1 };
        let a = span.start + n / PARTS;
        let b = span.start + 2 * n / PARTS;
        let band = |start: usize, end: usize, part: usize| {
            let sum = self.pool(start, end);
            let target = &saved.vector[part * WIDTH..(part + 1) * WIDTH];
            let (mut dot, mut x, mut y) = (0., 0., 0.);
            for (&v, &w) in sum.iter().zip(target) {
                let w = f32::from(w);
                dot += v * w;
                x += v * v;
                y += w * w;
            }
            dot / (x * y).max(1.).sqrt()
        };
        let mut best = 0f32;
        // A boundary may not empty a band or include a neighbouring word.
        let mut ends = [None; 2 * MAX_SHIFT + 1];
        for x in (a - radius).max(span.start + 1)..=a + radius {
            let first = band(span.start, x, 0);
            if first < FLOOR {
                continue;
            }
            for y in (b - radius).max(x + 1)..=(b + radius).min(span.end - 1) {
                let last = *ends[y - (b - radius)].get_or_insert_with(|| band(y, span.end, 2));
                if last < FLOOR {
                    continue;
                }
                let middle = band(x, y, 1);
                if middle >= FLOOR {
                    let shifts = x.abs_diff(a) + y.abs_diff(b);
                    best = best.max((first + middle + last) / PARTS as f32 - SHIFT_COST * shifts as f32);
                }
            }
        }
        best
    }

    // X-ASR emits one token boundary every 40 ms at best. On fast speech
    // either edge can include a pause. Only trim inside the aligned word,
    // never borrow frames from a neighbour or change the enrollment span.
    fn agreement(&self, span: std::ops::Range<usize>, saved: &Template) -> Option<f32> {
        self.scores(span, saved).map(|(_, best)| best)
    }

    fn scores(&self, span: std::ops::Range<usize>, saved: &Template) -> Option<(f32, f32)> {
        const TRIM_COST: f32 = 0.01;
        if !LENGTHS.contains(&span.len()) || !saved.accepts_duration(span.len()) {
            return None;
        }
        let full = self.extract(span.start, span.len())?;
        let mut best = saved.similarity(&full);
        for (left, right) in [(1, 0), (0, 1), (1, 1)] {
            let steps = span.len() - left - right;
            if saved.accepts_duration(steps)
                && let Some(trimmed) = self.extract(span.start + left, steps)
            {
                best = best.max(saved.similarity(&trimmed) - TRIM_COST * (left + right) as f32);
            }
        }
        // One observation cannot establish a person's rhythm. Keep the
        // original fixed bands until another consistent correction arrives.
        let fixed = best;
        if saved.count >= 2 && best >= CONSISTENT {
            for (left, right) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let window = span.start + left..span.end - right;
                if LENGTHS.contains(&window.len()) && saved.accepts_duration(window.len()) {
                    best = best.max(self.paced(window, saved) - TRIM_COST * (left + right) as f32);
                }
            }
        }
        Some((fixed, best))
    }
}

fn quantize(values: &[f32], out: &mut Vec<i8>) {
    let power = values.iter().map(|x| x * x).sum::<f32>();
    // Scale a unit vector up before rounding, saturating isolated outliers.
    let scale = 512.0 / power.sqrt().max(1e-6);
    out.extend(values.iter().map(|x| (x * scale).round() as i8));
}

struct Segment {
    start: usize,
    end: usize,
    pieces: Vec<(usize, usize)>,
    frames: Frames,
}

impl Segment {
    fn close(&mut self, end: usize) {
        if end >= self.end {
            return;
        }
        self.end = end;
        // Keep one timestamp to locate the end of the last complete word.
        // Discard overlapping audio features when the next window takes over.
        if let Some(i) = self.pieces.iter().position(|p| p.0 >= end) {
            self.pieces.truncate(i + 1);
            self.frames.0.truncate(self.pieces[i].1 * WIDTH);
            self.frames.0.shrink_to_fit();
        }
    }
}

/// Short-lived evidence for one submitted dictation. Discarded on timeout or helper exit.
#[derive(Default)]
pub struct Trace {
    chunks: VecDeque<Segment>,
    text: String,
}

/// Did this occurrence clear the decoder's similarity floor?
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Matches {
    /// Equal thirds, including the normal one-frame edge trims.
    pub fixed: bool,
    /// The same comparison with eligible internal boundary shifts.
    pub adaptive: bool,
}

impl Trace {
    pub(crate) fn replace(&mut self, start: usize, heard: &Heard, active: &mut Personal) {
        while self.chunks.back().is_some_and(|c| c.start >= start) {
            self.chunks.pop_back();
        }
        if let Some(previous) = self.chunks.back_mut() {
            previous.close(start);
        }
        if let Some(frames) = active.frames.take() {
            if self.chunks.len() == WINDOWS {
                self.chunks.pop_front();
            }
            let pieces =
                heard.pieces.iter().map(|&(offset, sample)| (offset + start, sample / STEP)).collect();
            self.chunks.push_back(Segment { start, end: start + heard.text.len(), pieces, frames });
        }
    }

    pub(crate) fn finish(mut self, text: &str) -> Option<Self> {
        if self.chunks.is_empty() || text.is_empty() || text.len() > kotovox_core::dictation::MAX_TRACE_BYTES
        {
            return None;
        }
        self.text = text.to_ascii_lowercase();
        Some(self)
    }

    fn locate(&self, word: &str, offset: Option<usize>) -> Option<(&Frames, std::ops::Range<usize>)> {
        let word = word.to_ascii_lowercase();
        let at = match offset {
            Some(i) => word_at(&self.text, &word, i)?,
            None => unique(&self.text, &word)?,
        };
        let segment = self.chunks.iter().rev().find(|c| c.start <= at.start)?;
        if at.end > segment.end {
            return None;
        }
        let span = aligned(&self.text, at, &segment.pieces, &segment.frames)?;
        Some((&segment.frames, span))
    }

    /// Resolve exactly one full, unambiguous word to token times from the original decode.
    pub fn example(&self, word: &str) -> Option<Template> {
        self.example_at(word, None)
    }

    /// A verified original offset may disambiguate identical words. An
    /// invalid position must never silently select a different occurrence.
    pub fn example_at(&self, word: &str, offset: Option<usize>) -> Option<Template> {
        let (frames, span) = self.locate(word, offset)?;
        frames.extract(span.start, span.len())
    }

    /// Compare a word with an earlier template without enrolling it. Missing
    /// alignments and incompatible durations never match. This checks sound
    /// alone, independent of the spelling candidates in the final beam.
    pub fn compare(&self, word: &str, saved: &Template) -> Matches {
        self.locate(word, None)
            .and_then(|(frames, span)| frames.scores(span, saved))
            .map(|(fixed, best)| Matches { fixed: fixed > MINIMUM, adaptive: best > MINIMUM })
            .unwrap_or_default()
    }
}

fn unique(lower: &str, word: &str) -> Option<std::ops::Range<usize>> {
    let at = lower.find(word)?;
    if lower.rfind(word) != Some(at) {
        return None;
    }
    word_at(lower, word, at)
}

fn word_at(lower: &str, word: &str, at: usize) -> Option<std::ops::Range<usize>> {
    let end = at.checked_add(word.len())?;
    let letter = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if word.is_empty()
        || lower.get(at..end)? != word
        || (word.starts_with(letter) && lower[..at].ends_with(letter))
        || (word.ends_with(letter) && lower[end..].starts_with(letter))
    {
        return None;
    }
    Some(at..end)
}

fn aligned(
    text: &str,
    span: std::ops::Range<usize>,
    pieces: &[(usize, usize)],
    frames: &Frames,
) -> Option<std::ops::Range<usize>> {
    let &(byte, first) = pieces.iter().rev().find(|p| p.0 <= span.start)?;
    if !text.get(byte..span.start)?.trim().is_empty() {
        return None;
    }
    let last = match pieces.iter().find(|p| p.0 >= span.end) {
        Some(&(next, t)) if text.get(span.end..next)?.trim().is_empty() => t,
        None if span.end == text.len() => frames.len(),
        _ => return None,
    };
    (first < last && last <= frames.len()).then_some(first..last)
}

/// A close match can change the order of two complete answers by at most one score point.
const MINIMUM: f32 = 0.75;

struct Binding {
    heard: String,
    meant: String,
    saved: Template,
}

pub(crate) struct Personal {
    bindings: Vec<Binding>,
    frames: Option<Frames>,
}

impl Personal {
    pub(crate) fn new(names: &[Name], mut lookup: impl FnMut(&str, &str) -> Option<Template>) -> Self {
        let mut bindings = Vec::new();
        for name in names {
            for heard in &name.heard {
                if !name.ranks.iter().any(|(word, rank)| word.eq_ignore_ascii_case(heard) && rank.contested())
                    && let Some(saved) = lookup(heard, &name.text)
                {
                    bindings.push(Binding {
                        heard: heard.to_ascii_lowercase(),
                        meant: name.text.clone(),
                        saved,
                    });
                }
            }
        }
        Self { bindings, frames: None }
    }

    pub(crate) fn listen(&mut self, sounds: &Sounds) {
        self.frames = Frames::new(sounds);
    }
    pub(crate) fn discard(&mut self) {
        self.frames = None;
    }

    /// Build comparison keys only. The decoder must already have proposed the entire answer.
    pub(crate) fn options(
        &self,
        original: &Heard,
        readings: &kotovox_core::sound::Readings,
    ) -> Vec<(String, f32)> {
        let Some(frames) = &self.frames else {
            return Vec::new();
        };
        if self.bindings.is_empty() {
            return Vec::new();
        }
        let lower = original.text.to_ascii_lowercase();
        self.bindings
            .iter()
            .filter_map(|b| {
                let span = unique(&lower, &b.heard)?;
                // Words pronounced alike require linguistic evidence.
                if readings.sounds(&b.heard) == readings.sounds(&b.meant) {
                    return None;
                }
                let times = aligned(&original.text, span.clone(), &original.pieces, frames)?;
                let score = frames.agreement(times, &b.saved)?;
                if score <= MINIMUM {
                    return None;
                }
                let mut candidate = original.text.clone();
                candidate.replace_range(span, &b.meant);
                Some((candidate, ((score - MINIMUM) / (1.0 - MINIMUM)).min(1.0)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sounds(ch: usize) -> Sounds {
        let mut data = vec![0.0; 24 * WIDTH];
        for (i, frame) in data.chunks_exact_mut(WIDTH).enumerate() {
            frame[ch + (i / 4) % 6] = 1.0;
        }
        Sounds::new(data, WIDTH)
    }

    fn trace(text: &str) -> Trace {
        let mut t = Trace::default();
        let mut p = Personal::new(&[], |_, _| None);
        p.listen(&sounds(5));
        let h =
            Heard { text: text.into(), pieces: vec![(0, 0), (3, 4 * STEP), (8, 11 * STEP), (12, 15 * STEP)] };
        t.replace(0, &h, &mut p);
        t.finish(text).unwrap()
    }

    #[test]
    fn only_a_unique_aligned_word_teaches_its_sound() {
        let t = trace("用Rain Dock吧");
        let example = t.example("rain dock").unwrap();
        assert_eq!(example.steps, 11);
        assert_eq!(t.compare("Rain Dock", &example), Matches { fixed: true, adaptive: true });
        assert_eq!(t.compare("rain do", &example), Matches::default());
        assert_eq!(trace("用Rain Dock和Rain Dock").compare("Rain Dock", &example), Matches::default());
        assert!(t.example("ai").is_none());
        assert!(t.example("rain do").is_none());
        assert!(t.example("missing").is_none());
        assert!(trace("用Rain Dock和Rain Dock").example("Rain Dock").is_none());
        assert!(trace("用Rain Docked").example("Rain Dock").is_none());
        assert!(trace("用Rain_Dock").example("Rain").is_none());
    }

    #[test]
    fn repeated_words_require_the_exact_original_byte_and_frame_span() {
        let mut trace = Trace::default();
        let mut personal = Personal::new(&[], |_, _| None);
        personal.listen(&sounds(5));
        let text = "用Rain Dock和Rain Dock。";
        let second = text.rfind("Rain Dock").unwrap();
        let utterance = Heard {
            text: text.into(),
            pieces: vec![
                (0, 0),
                (3, 2 * STEP),
                (8, 5 * STEP),
                (12, 9 * STEP),
                (second, 11 * STEP),
                (second + 5, 15 * STEP),
                (second + 9, 22 * STEP),
            ],
        };
        trace.replace(0, &utterance, &mut personal);
        let trace = trace.finish(text).unwrap();
        assert!(trace.example("Rain Dock").is_none());
        assert_eq!(trace.example_at("rain dock", Some(3)).unwrap().steps, 7);
        assert_eq!(trace.example_at("Rain Dock", Some(second)).unwrap().steps, 11);
        for start in [0, 1, 2, 4, second - 1, second + 1, text.len(), usize::MAX] {
            assert!(trace.example_at("Rain Dock", Some(start)).is_none());
        }
        assert!(trace.example_at("Rain Doc", Some(second)).is_none());
        assert!(trace.example_at("ain Dock", Some(second + 1)).is_none());
        assert!(trace.example_at("", Some(second)).is_none());
    }

    #[test]
    fn cancelling_one_band_does_not_corrupt_a_profile() {
        let mut first = Template::from_parts(12, vec![18; SIZE], 1).unwrap();
        let mut values = vec![18; SIZE];
        values[..WIDTH].fill(-18);
        let next = Template::from_parts(8, values, 1).unwrap();
        assert!(!first.observe(&next));
        assert_eq!(first.parts(), (12, [18; SIZE].as_slice(), 1));
    }

    #[test]
    fn an_unrelated_or_implausibly_long_observation_leaves_no_trace() {
        let mut saved = trace("用Rain Dock吧").example("rain dock").unwrap();
        let reference = saved.clone();
        let other = Frames::new(&sounds(88)).unwrap().extract(4, 11).unwrap();
        assert!(!saved.observe(&other));
        let long = Template::from_parts(23, reference.vector.clone(), 1).unwrap();
        assert!(!saved.observe(&long));
        assert_eq!(saved.parts(), reference.parts());
    }

    #[test]
    fn a_slightly_late_boundary_can_be_trimmed_but_not_extended() {
        let mut frames = Frames(vec![0; WIDTH * 12]);
        for i in 0..12 {
            let channel = match i {
                1..=3 => 1,
                4..=6 => 2,
                7..=9 => 3,
                _ => 4,
            };
            frames.0[i * WIDTH + channel] = 127;
        }
        let saved = frames.extract(1, 9).unwrap();
        let raw = saved.similarity(&frames.extract(0, 11).unwrap());
        let matched = frames.agreement(0..11, &saved).unwrap();
        assert!(matched > raw && matched > 0.97 && matched < 1.);
        assert!(frames.agreement(0..3, &saved).is_none());
        assert!(frames.agreement(0..13, &saved).is_none());
        assert!(frames.agreement(4..11, &saved).unwrap() < matched);
    }

    #[test]
    fn one_quick_syllable_need_not_shorten_the_whole_word() {
        let frames = |sequence: &[usize]| {
            let mut frames = Frames(vec![0; sequence.len() * WIDTH]);
            for (i, &channel) in sequence.iter().enumerate() {
                frames.0[i * WIDTH + channel] = 127;
            }
            frames
        };
        let first = frames(&[1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3]).extract(0, 12).unwrap();
        let mut saved = first.clone();
        let quick = frames(&[4, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 3, 3, 4]);
        let even = saved.similarity(&quick.extract(1, 12).unwrap());
        let fixed = quick.agreement(1..13, &saved).unwrap();
        assert!(saved.observe(&first));
        let score = quick.agreement(1..13, &saved).unwrap();
        assert!(score > fixed);
        assert!(score > even + 0.1 && score > 0.97 && score < 1.);
        // A matching final band just outside the word must not help.
        let different = frames(&[1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 3, 3, 3, 3]);
        assert!(different.agreement(0..12, &saved).unwrap() < MINIMUM);
        assert_eq!(different.paced(0..12, &saved), 0.);
        assert_eq!(saved.parts().2, 2);
    }

    #[test]
    fn a_shift_cannot_empty_the_shortest_band_or_overrun_the_last_frame() {
        for n in LENGTHS {
            let f = Frames(vec![1; WIDTH * n]);
            let mut saved = f.extract(0, n).unwrap();
            assert!(saved.observe(&f.extract(0, n).unwrap()));
            assert!(f.agreement(0..n, &saved).unwrap() > 0.999);
            assert_eq!(f.agreement(1..n + 1, &saved), None);
        }
    }

    #[test]
    fn matching_is_local_bounded_and_disabled_by_an_explicit_reverse_edit() {
        use kotovox_core::context::{Features, Preference};
        let mut template = trace("用Rain Dock吧").example("rain dock").unwrap();
        assert!(template.observe(&template.clone()));
        assert_eq!(template.count, 2);
        let mut name = Name { heard: vec!["rain dock".into()], ..Name::new("RainDart") };
        let make = |n: &Name| Personal::new(std::slice::from_ref(n), |_, _| Some(template.clone()));
        let mut p = make(&name);
        p.listen(&sounds(5));
        let readings = kotovox_core::sound::Readings::default();
        let mut original =
            Heard { text: "用Rain Dock吧".into(), pieces: vec![(0, 0), (3, 4), (8, 11), (12, 15)] };
        let options = p.options(&original, &readings);
        assert_eq!(options[0].0, "用RainDart吧");
        assert!(options[0].1 > 0.99);
        original.text = "用Rain Rock吧".into();
        assert!(p.options(&original, &readings).is_empty());
        original.text = "用Rain Dock吧".into();
        p.listen(&sounds(55));
        assert!(p.options(&original, &readings).is_empty());
        let mut preference = Preference::default();
        preference.observe(&Features::normalized([1.0; kotovox_core::context::WIDTH]).unwrap(), false);
        name.ranks.push(("Rain Dock".into(), preference));
        let mut p = make(&name);
        p.listen(&sounds(5));
        assert!(p.options(&original, &readings).is_empty());
    }

    #[test]
    fn settled_windows_discard_overlap_but_keep_the_last_alignment() {
        let mut t = Trace::default();
        let mut p = Personal::new(&[], |_, _| None);
        let mut text = String::new();
        for word in ["Rain", "Pine", "Cloud", "Leaf", "Sky"] {
            p.listen(&sounds(5));
            let h = Heard {
                text: format!("{word} more"),
                pieces: vec![(0, 0), (word.len(), 10 * STEP), (word.len() + 1, 11 * STEP)],
            };
            t.replace(text.len(), &h, &mut p);
            text += word;
            text.push(' ');
        }
        t = t.finish(&(text + "more")).unwrap();
        assert_eq!(t.example("cloud").unwrap().steps, 10);
        assert!(t.example("cloud leaf").is_none());
        assert_eq!(t.chunks[0].frames.len(), 11);
        assert_eq!(t.chunks.len(), WINDOWS);
        assert!(t.example("rain").is_none());
    }

    #[test]
    fn a_revised_preview_cannot_leave_old_alignment_or_cross_a_cut() {
        let mut t = trace("用Rain Dock吧");
        let mut p = Personal::new(&[], |_, _| None);
        let h = Heard { text: "other".into(), pieces: vec![(0, 0)] };
        p.listen(&sounds(8));
        t.replace(8, &h, &mut p);
        assert!(t.example("rain dock").is_none());
        p.listen(&sounds(55));
        t.replace(0, &h, &mut p);
        assert_eq!(t.chunks.len(), 1);
        assert!(t.example("rain dock").is_none());
        assert!(Frames::new(&Sounds::new(vec![0.0; 36], 3)).is_none());
        assert!(Frames::new(&Sounds::new(vec![0.0; WIDTH * 20], WIDTH)).unwrap().extract(0, 9).is_none());
    }
}
