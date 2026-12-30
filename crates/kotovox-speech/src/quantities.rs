//! Match a written specification to a spoken reading of the same value.
//! A unit can break a close tie only if X-ASR actually proposed it.
use crate::Heard;
use kotovox_core::{
    measure::{self, numeric},
    sound::Readings,
};
use std::ops::Range;

const LIMIT: usize = 4;
// Even a complete value and unit in the field may shift the odds by
// at most ten to one. Strong language evidence against the unit vetoes it.
pub(crate) const CEILING: f32 = std::f32::consts::LN_10;

struct Form {
    text: String,
    unit: usize,
    written: String,
    strength: f32,
}

#[derive(Default)]
pub(crate) struct Quantities {
    forms: Vec<Form>,
    before: String,
}

impl Quantities {
    pub(crate) fn new<'a>(before: &'a str, topics: impl Iterator<Item = (&'a str, f32)>) -> Self {
        // The line can support the literal words even without a measurement.
        let mut result = Self { before: before.into(), ..Self::default() };
        let near = measure::in_text(before).rev().map(|s| (s, 1.0));
        let mut seen = Vec::new();
        for (written, strength) in near.chain(topics) {
            if seen.contains(&written) {
                continue;
            }
            let forms = measure::readings(written);
            if forms.is_empty() {
                continue;
            }
            seen.push(written);
            for (text, unit) in forms {
                result.forms.push(Form {
                    text,
                    unit,
                    written: written.into(),
                    strength: strength.clamp(0., 1.),
                });
            }
            if seen.len() == LIMIT {
                break;
            }
        }
        result
    }

    fn is_empty(&self) -> bool {
        self.forms.is_empty()
    }

    pub(crate) fn relevant(&self, text: &str) -> bool {
        !self.is_empty()
            || text.char_indices().any(|(i, c)| measure::scale(c).is_some() && text[..i].ends_with(numeric))
    }

    /// A short pair of near-homophones following digits and a letter is
    /// ambiguous even on the first mention. Ask the reader on both branches
    /// of the speech beam. With no written cue it can break a tie either way.
    pub(crate) fn bonus(
        &self,
        current: &str,
        alternative: &str,
        readings: &Readings,
        language: impl FnOnce() -> Option<f32>,
    ) -> f32 {
        let written = self.support(current, alternative, readings);
        if written == 0. && !after_scale(current, alternative, readings, &self.before) {
            return 0.;
        }
        let Some(gain) = language() else { return 0. };
        if gain < -CEILING {
            return 0.;
        }
        (written * CEILING).max((gain * 0.75).clamp(0., 1.))
    }

    fn matches<'a>(&'a self, text: &str) -> impl Iterator<Item = (Range<usize>, &'a Form)> {
        let joined = |c: char| c.is_ascii_alphanumeric() || c == '_';
        self.forms.iter().flat_map(move |form| {
            text.match_indices(&form.text).filter_map(move |(at, matched)| {
                let end = at + matched.len();
                let before = &text[..at];
                let longer = before.ends_with(|c: char| joined(c) || numeric(c))
                    || before.strip_suffix(['点', '.']).is_some_and(|b| b.ends_with(numeric));
                (!longer && !text[end..].starts_with(joined)).then_some((at..end, form))
            })
        })
    }

    /// Require identical text outside the unit and at most one differing
    /// phone. A recent mention of the competing words vetoes this bonus.
    fn support(&self, current: &str, alternative: &str, readings: &Readings) -> f32 {
        self.matches(alternative)
            .find_map(|(span, form)| {
                let start = span.end - form.unit;
                let old =
                    current.strip_prefix(&alternative[..start])?.strip_suffix(&alternative[span.end..])?;
                (!self.before.contains(old) && similar(old, &alternative[start..span.end], readings))
                    .then_some(form.strength)
            })
            .unwrap_or_default()
    }

    /// Render only an exact spoken match. Treat the number and unit as one
    /// time-aligned span so a long recording cannot settle half a number.
    pub(crate) fn render(&self, heard: &mut Heard) {
        if self.is_empty() {
            return;
        }
        let mut edits: Vec<_> = self.matches(&heard.text).collect();
        edits.sort_by_key(|(span, _)| (span.start, std::cmp::Reverse(span.end)));
        let mut until = 0;
        edits.retain(|(span, _)| {
            if span.start < until {
                return false;
            }
            until = span.end;
            true
        });
        for (span, form) in edits.into_iter().rev() {
            heard.text.replace_range(span.clone(), &form.written);
            for (byte, _) in &mut heard.pieces {
                if *byte >= span.end {
                    *byte = *byte - span.len() + form.written.len();
                } else if *byte > span.start {
                    *byte = span.start;
                }
            }
        }
    }
}

fn similar(old: &str, new: &str, readings: &Readings) -> bool {
    if old.len() != new.len() || !old.chars().chain(new.chars()).all(|c| readings.get(c).is_some()) {
        return false;
    }
    let a = readings.sounds(old);
    let b = readings.sounds(new);
    a.len() >= 3 && a.len() == b.len() && a.iter().zip(b).filter(|(x, y)| **x != *y).count() <= 1
}

fn after_scale(current: &str, alternative: &str, readings: &Readings, before: &str) -> bool {
    if current.len() != alternative.len() {
        return false;
    }
    current.char_indices().any(|(i, c)| {
        if measure::scale(c).is_none() || !current[..i].ends_with(numeric) {
            return false;
        }
        // Two Han characters, with everything outside the pair identical.
        let start = i + 1;
        let end = start + 6;
        let Some(a) = current.get(start..end) else {
            return false;
        };
        let Some(b) = alternative.get(start..end) else {
            return false;
        };
        current[..start] == alternative[..start]
            && current[end..] == alternative[end..]
            && !before.contains(a)
            && (measure::unit_reading(a) || measure::unit_reading(b))
            && similar(a, b, readings)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_only_the_attested_value_and_unit() {
        let q = Quantities::new("支持16bit/44.1kHz，另有0.5ms、96kHz。", std::iter::empty());
        let render = |text: &str| {
            let mut heard = Heard {
                text: text.into(),
                pieces: text.char_indices().enumerate().map(|(n, (i, _))| (i, n)).collect(),
            };
            q.render(&mut heard);
            for (n, &(i, time)) in heard.pieces.iter().enumerate() {
                assert!(heard.text.is_char_boundary(i));
                assert_eq!(n, time);
            }
            assert!(heard.pieces.windows(2).all(|p| p[0].0 <= p[1].0));
            heard.text
        };
        assert_eq!(render("设成十六比特、四十四点一千赫兹，等零点五毫秒。"), "设成16bit、44.1kHz，等0.5ms。");
        assert_eq!(render("九十六K赫兹好，九十六k赫兹好。"), "96kHz好，96kHz好。");
        for text in [
            "一百九十六K赫兹",
            "一百点九十六K赫兹",
            "九十六兆赫兹",
            "九十六K个字",
            "九十六K",
            "九十六个字",
            "九十六千赫兹Extra",
            "foo九十六千赫兹",
            "四十四点二千赫兹",
        ] {
            assert_eq!(render(text), text);
        }
    }

    #[test]
    fn a_stale_measurement_cannot_displace_an_explicit_word_in_the_line() {
        let r = Readings::from_pinyin(&[('个', "ge"), ('字', "zi"), ('赫', "he"), ('兹', "zi")]);
        let current = "显示九十六K个字啊。";
        let other = "显示九十六K赫兹啊。";
        let cue = |s: &str| Quantities::new(s, [("96kHz", 0.75)].into_iter());
        let q = cue("");
        assert_eq!(q.support(current, other, &r), 0.75);
        assert_eq!(q.support(current, "显示九十六K赫兹。", &r), 0.);
        assert_eq!(q.support(current, "显示八十六K赫兹啊。", &r), 0.);
        assert_eq!(q.support(current, "设为九十六K赫兹啊。", &r), 0.);
        assert_eq!(cue("写了几个字").support(current, other, &r), 0.);
        assert_eq!(q.support(current, other, &Readings::default()), 0.);
        assert_eq!(q.bonus(current, other, &r, || Some(-4.)), 0.);
        assert_eq!(cue("写了几个字").bonus(current, other, &r, || Some(2.)), 0.);
        let literal = Quantities::new("写了几个字", std::iter::empty());
        assert_eq!(literal.bonus(current, other, &r, || Some(2.)), 0.);
        assert_eq!(q.bonus(current, other, &r, || None), 0.);
        let cold = Quantities::default();
        assert!(cold.bonus(current, other, &r, || Some(3.)) > 0.);
        assert_eq!(cold.bonus(current, other, &r, || Some(-1.)), 0.);
        assert_eq!(cold.bonus("九十六A个字", "九十六A赫兹", &r, || Some(3.)), 0.);
        assert_eq!(cold.bonus("调到K个字", "调到K赫兹", &r, || Some(3.)), 0.);
        assert_eq!(cold.bonus("九十六K个字", "九十八K赫兹", &r, || Some(3.)), 0.);
    }
}
