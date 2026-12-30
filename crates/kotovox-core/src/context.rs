//! A small online classifier for one dictation correction. The features are
//! transient. Only signed, quantized coefficients travel with the word pair.

/// A fixed width keeps each correction small regardless of the embedding size.
pub const WIDTH: usize = 128;
/// Stop before a distant sentence can affect the next word.
pub const WINDOW: usize = 16;
/// A smaller cosine difference is a tie for both learning and recognition.
pub const READING_TIE: f32 = 0.001;
const SCALE: f32 = 48.0;

/// Unit-length representation of the words before a candidate, used once.
#[derive(PartialEq)]
pub struct Features {
    lexical: [f32; WIDTH],
    meaning: Option<[f32; WIDTH]>,
}

impl Features {
    /// Read the normalized context for a downstream scoring head.
    pub fn values(&self) -> &[f32; WIDTH] {
        &self.lexical
    }

    /// Unknown or empty context provides no evidence in either direction.
    pub fn normalized(values: [f32; WIDTH]) -> Option<Self> {
        Some(Self { lexical: unit(values)?, meaning: None })
    }

    /// Attach the reading of this exact prefix, if the model has evaluated it.
    pub fn with_meaning(mut self, values: [f32; WIDTH]) -> Self {
        self.meaning = unit(values);
        self
    }
}

fn unit(mut values: [f32; WIDTH]) -> Option<[f32; WIDTH]> {
    let norm = values.iter().map(|x| x * x).sum::<f32>().sqrt();
    if !norm.is_finite() || norm <= f32::EPSILON {
        return None;
    }
    values.iter_mut().for_each(|x| *x /= norm);
    Some(values)
}

// Learn each use separately. A dozen mentions on one side must not get
// twelve times the vote of a single deliberate edit on the other side.
#[derive(Clone, Debug, Eq, PartialEq)]
struct Reading {
    count: u8,
    weights: [i8; WIDTH],
}

impl Default for Reading {
    fn default() -> Self {
        Self { count: 0, weights: [0; WIDTH] }
    }
}

impl Reading {
    fn direction(center: [f32; WIDTH]) -> Option<[i8; WIDTH]> {
        let peak = center.iter().copied().map(f32::abs).fold(0., f32::max);
        (peak > f32::EPSILON).then(|| center.map(|x| (x * 127. / peak).round() as i8))
    }

    fn observe(&mut self, values: &[f32; WIDTH]) {
        let n = f32::from(self.count.min(7));
        // Retain the direction, even in a model with a few large components.
        let mut center = unit(self.weights.map(f32::from)).unwrap_or([0.; WIDTH]);
        for (a, b) in center.iter_mut().zip(values) {
            *a = n * *a + *b;
        }
        if let Some(weights) = Self::direction(center) {
            self.weights = weights;
            self.count = self.count.saturating_add(1);
        }
    }

    // Change only the contradicted use. Preserve its direction in the
    // plane perpendicular to this edit so other contexts move less.
    fn limit_agreement(&mut self, values: &[f32; WIDTH], old: f32, limit: f32) {
        if old >= 0.9999 {
            // An almost parallel vector has no reliable perpendicular part.
            // Drop this direction and use the updated lexical evidence.
            *self = Self::default();
            return;
        }
        let Some(mut center) = unit(self.weights.map(f32::from)) else { return };
        let limit = limit.clamp(-0.99, 0.99);
        let residual = (1. - old * old).max(0.);
        // Recompose a unit vector with the new cosine along the edit.
        if residual <= f32::EPSILON || limit >= old {
            return;
        }
        let scale = ((1. - limit * limit) / residual).sqrt();
        for (y, x) in center.iter_mut().zip(values) {
            *y = (*y - old * x) * scale + limit * x;
        }
        if let Some(weights) = Self::direction(center) {
            self.weights = weights;
        }
    }

    fn agreement(&self, values: &[f32; WIDTH]) -> Option<f32> {
        let weights = unit(self.weights.map(f32::from))?;
        Some(weights.iter().zip(values).map(|(a, b)| a * b).sum())
    }
}

/// A bounded preference learned separately for each heard and intended spelling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Preference {
    weights: [i8; WIDTH],
    opposed: bool,
    // Allocate this only for corrections with evaluated model states.
    readings: Option<Box<[Reading; 2]>>,
}

impl Default for Preference {
    fn default() -> Self {
        Self { weights: [0; WIDTH], opposed: false, readings: None }
    }
}

impl Preference {
    /// Signed margin. An edit in the same context should score near +1.
    pub fn score(&self, context: &Features) -> f32 {
        self.weights.iter().zip(context.values()).map(|(&w, &x)| f32::from(w) * x).sum::<f32>() / SCALE
    }

    /// Cosine similarity to the contexts where the user confirmed the
    /// correction. Unlike contrast, this works before the first undo.
    pub fn correction_similarity(&self, context: &Features) -> Option<f32> {
        self.readings.as_ref()?[1].agreement(context.meaning.as_ref()?)
    }

    /// Cosine advantage of the corrected spelling over the original words.
    /// A single direction, an old row or a missing model state cannot decide.
    pub fn contrast(&self, context: &Features) -> Option<f32> {
        let [literal, preferred] = self.readings.as_deref()?;
        let values = context.meaning.as_ref()?;
        Some(preferred.agreement(values)? - literal.agreement(values)?)
    }

    /// Whether the user explicitly restored the original spelling in some context.
    pub fn contested(&self) -> bool {
        self.opposed
    }

    /// Both spellings are valid, even if the edit happened on an empty line.
    pub(crate) fn oppose(&mut self) {
        self.opposed = true;
    }

    /// Passive-aggressive update with unit inputs and a cap on the step.
    /// A repeated example that already clears the margin needs no further update.
    pub fn observe(&mut self, context: &Features, prefer: bool) {
        let target = if prefer { 1.0 } else { -1.0 };
        let reversed = self.contrast(context).is_some_and(|lead| target * lead < -READING_TIE);
        let change = target * (1.0 - target * self.score(context)).clamp(0.0, 2.0);
        self.opposed |= !prefer;
        for (w, x) in self.weights.iter_mut().zip(context.values()) {
            *w = (f32::from(*w) + change * x * SCALE).round() as i8;
        }
        if let Some(values) = &context.meaning {
            let i = usize::from(prefer);
            let readings = self.readings.get_or_insert_with(Box::default);
            readings[i].observe(values);
            // Only a confirmed edit can contradict an existing comparison.
            // If averaging already resolved it, leave both directions alone.
            if reversed
                && let (Some(correct), Some(old)) =
                    (readings[i].agreement(values), readings[1 - i].agreement(values))
                && correct <= old + READING_TIE
            {
                // Leave room for rephrasing without treating a correction
                // as another observation of the discarded spelling.
                const LEAD: f32 = 0.20;
                readings[1 - i].limit_agreement(values, old, correct - LEAD);
            }
        }
    }

    /// Store the feature version so an incompatible future representation is ignored.
    pub(crate) fn encode(&self) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(3 + 2 * WIDTH);
        out.push_str(if self.readings.is_some() { "v3" } else { "v2" });
        out.push(if self.opposed { '-' } else { '+' });
        for &w in &self.weights {
            let _ = write!(&mut out, "{:02x}", w as u8);
        }
        if let Some(readings) = &self.readings {
            for reading in readings.iter() {
                let _ = write!(&mut out, "{:02x}", reading.count);
                for &w in &reading.weights {
                    let _ = write!(&mut out, "{:02x}", w as u8);
                }
            }
        }
        out
    }

    pub(crate) fn decode(text: &str) -> Option<Self> {
        const OLD: usize = 3 + WIDTH * 2;
        let extended = text.starts_with("v3");
        let expected = if extended { OLD + 4 * (WIDTH + 1) } else { OLD };
        if text.len() != expected || !text.is_ascii() {
            return None;
        }
        let opposed = match &text[..3] {
            "v2-" | "v3-" => true,
            "v2+" | "v3+" => false,
            _ => return None,
        };
        let mut bytes = (3..expected).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).ok());
        let mut result = Self { opposed, ..Self::default() };
        for w in &mut result.weights {
            *w = bytes.next()?? as i8;
        }
        if extended {
            let mut readings = Box::<[Reading; 2]>::default();
            for reading in readings.iter_mut() {
                reading.count = bytes.next()??;
                for w in &mut reading.weights {
                    *w = bytes.next()?? as i8;
                }
                if (reading.count == 0) != reading.weights.iter().all(|&w| w == 0) {
                    return None;
                }
            }
            if !opposed && readings[0].count > 0 {
                return None;
            }
            result.readings = Some(readings);
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_one_reading_preserves_neighbors_and_the_original_file_format() {
        let cue = |i| {
            let mut v = [0.; WIDTH];
            v[i] = 1.;
            Features::normalized(v).unwrap().with_meaning(v)
        };
        for prefer in [false, true] {
            let mut p = Preference::default();
            for i in 0..4 {
                p.observe(&cue(i), (i < 2) == prefer);
            }
            let bytes = p.encode();
            p.observe(&cue(0), !prefer);
            let updated = p.encode();
            assert_eq!(updated.len(), bytes.len());
            let mut p = Preference::decode(&updated).unwrap();
            for i in 0..4 {
                assert_eq!(p.contrast(&cue(i)).unwrap() > 0., (i == 1) == prefer);
            }
            p.observe(&cue(0), prefer);
            assert_eq!(p.contrast(&cue(0)).unwrap() > 0., prefer);
        }
    }

    #[test]
    fn two_readings_share_a_lexical_cue_and_survive_a_reload() {
        let example = |i| {
            let mut v = [0.; WIDTH];
            v[i] = 1.;
            Features::normalized([1.; WIDTH]).unwrap().with_meaning(v)
        };
        let (a, b) = (example(7), example(117));
        let mut p = Preference::default();
        for _ in 0..40 {
            p.observe(&a, true);
        }
        assert!(p.correction_similarity(&a).unwrap() > 0.99);
        assert_eq!(p.correction_similarity(&b), Some(0.));
        assert_eq!(p.contrast(&b), None);
        p.observe(&b, false);
        let bytes = p.encode();
        assert!(bytes.starts_with("v3-"));
        assert!(Preference::decode(&bytes[..bytes.len() - 1]).is_none());
        assert!(Preference::decode(&bytes.replace("v3-", "v3+")).is_none());
        assert!(Preference::decode(&bytes.replace("7f", "gg")).is_none());
        let p = Preference::decode(&bytes).unwrap();
        assert!(p.contrast(&a).unwrap() > 0.99);
        assert!(p.contrast(&b).unwrap() < -0.99);
        assert!(p.correction_similarity(&a).unwrap() > 0.99);
        assert!(p.correction_similarity(&Features::normalized([1.; WIDTH]).unwrap()).is_none());
        assert_eq!(p.contrast(&Features::normalized([1.; WIDTH]).unwrap()), None);
    }

    #[test]
    fn old_lexical_preferences_do_not_require_two_new_edits_to_work() {
        let a = Features::normalized([1.; WIDTH]).unwrap();
        let b = Features::normalized([-1.; WIDTH]).unwrap().with_meaning([1.; WIDTH]);
        let mut p = Preference::default();
        p.observe(&a, true);
        assert!(p.encode().starts_with("v2+"));
        let serialized = p.encode();
        assert_eq!(Preference::decode(&serialized), Some(p));
        let mut p = Preference::decode(&serialized).unwrap();
        p.observe(&b, false);
        assert!(p.contested() && p.score(&a) > 0.90 && p.score(&b) < -0.90);
        assert!(p.correction_similarity(&b).is_none());
        assert!(p.contrast(&b).is_none());
    }
    #[test]
    fn contradictory_examples_are_local_and_reversible() {
        let example = |i| {
            let mut v = [0.; WIDTH];
            v[i] = 1.;
            Features::normalized(v).unwrap()
        };
        let (project, ordinary) = (example(5), example(9));
        let mut p = Preference::default();
        for _ in 0..100 {
            p.observe(&project, true);
        }
        p.observe(&ordinary, false);
        assert!(p.score(&project) > 0.99 && p.score(&ordinary) < -0.99 && p.contested());
        assert_eq!(Preference::decode(&p.encode()), Some(p.clone()));
        p.observe(&ordinary, true);
        assert!(p.score(&ordinary) > 0.99);
        assert!(Preference::decode(&p.encode().replace("v2", "v1")).is_none());
        assert!(Preference::decode(&"字".repeat(WIDTH)).is_none());
        assert!(Features::normalized([f32::NAN; WIDTH]).is_none());
        assert!(Features::normalized([0.; WIDTH]).is_none());
    }
}
