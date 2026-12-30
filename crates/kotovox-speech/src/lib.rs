//! Turns recorded speech into the text the speaker meant.
//!
//! [`Listener`] hears a few seconds at once. It puts four parts together: [`transducer`] hears, a
//! language model reads, [`names`] knows what the speaker is likely to talk about, and [`decode`]
//! weighs all of that against each other. [`recording`] uses it for speech of any length.

pub mod decode;
pub mod features;
pub mod names;
pub mod page;
pub mod pronunciation;
mod quantities;
pub mod recording;
mod terms;
pub mod transducer;

pub use decode::Heard;

use decode::{Circumstances, Weights};
use features::RATE;
use kotovox_core::lexicon::Lexicon;
use kotovox_core::lm::LanguageModel;
use kotovox_core::sound::Readings;
use names::{Name, Names};
use page::Page;
use std::path::Path;
use std::sync::Arc;
use transducer::{Listening, STEP, Transducer};

/// Something that keeps the speech model from working.
#[derive(Debug)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

/// Silence added to the end, or the last syllable is cut.
const SILENCE: usize = RATE / 5;

/// What turns sound into text. Tests use something simpler than a speech model.
pub trait Ears {
    /// Writes down 16 kHz mono sound that continues the text `before` the cursor. The pieces of
    /// the text are placed by samples.
    fn hear(&mut self, samples: &[f32], before: &str, names: &mut Names) -> Result<Heard, Error>;
    /// Drop an obsolete preview without returning a truncated transcript.
    fn hear_until(
        &mut self,
        samples: &[f32],
        before: &str,
        names: &mut Names,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<Heard>, Error> {
        if stop() {
            return Ok(None);
        }
        self.hear(samples, before, names).map(Some)
    }
    /// Prepares names for [`hear`](Self::hear).
    fn prepare(&self, names: Vec<Name>) -> Names {
        Names::new(names, &Readings::default())
    }
    /// How well known each lower-case word is in general, see [`Name::known`].
    fn familiarity(&mut self, words: &[&str]) -> Vec<f32> {
        vec![0.0; words.len()]
    }
    /// Forgets the text of the last recording. Until then, hearing more of it is quicker.
    fn forget(&mut self) {}
}

/// Hears recordings and writes them down.
pub struct Listener {
    ear: Transducer,
    reader: Option<Box<dyn LanguageModel>>,
    readings: Readings,
    lexicon: Option<Arc<Lexicon>>,
    weights: Weights,
}

impl Listener {
    /// Disable optional removals while retaining acoustic and vocabulary scoring.
    pub fn set_verbatim(&mut self, enabled: bool) {
        self.weights.verbatim = enabled;
    }

    /// Loads the speech model. The language model and the dictionary are optional. Without the
    /// first, text is written as it sounds. Without the second, only Latin names are recognized.
    pub fn load(
        model: &Path,
        threads: usize,
        reader: Option<Box<dyn LanguageModel>>,
        lexicon: Option<Arc<Lexicon>>,
    ) -> Result<Self, Error> {
        let weights = if reader.is_some() { Weights::default() } else { Weights::unread() };
        let readings = lexicon.as_deref().map(Readings::new).unwrap_or_default();
        Ok(Self { ear: Transducer::load(model, threads)?, reader, readings, lexicon, weights })
    }
}

impl Ears for Listener {
    fn hear(&mut self, samples: &[f32], before: &str, names: &mut Names) -> Result<Heard, Error> {
        Ok(self.hear_until(samples, before, names, &|| false)?.unwrap_or_default())
    }

    fn hear_until(
        &mut self,
        samples: &[f32],
        before: &str,
        names: &mut Names,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<Heard>, Error> {
        if stop() {
            return Ok(None);
        }
        let mut padded = Vec::with_capacity(samples.len() + SILENCE);
        padded.extend_from_slice(samples);
        padded.resize(samples.len() + SILENCE, 0.0);
        let sounds = self.ear.listen(&padded)?;
        if stop() {
            return Ok(None);
        }
        names.observe_encoder(&sounds);
        let reader = self.reader.as_mut().map(|r| r.as_mut() as &mut dyn LanguageModel);
        let mut page = Page::new(before, reader);
        let mut ear = Listening { model: &mut self.ear, sounds: &sounds };
        let about = Circumstances { readings: &self.readings, names, weights: &self.weights };
        let Some(mut heard) = decode::decode_until(&mut ear, &mut page, about, stop)? else {
            return Ok(None);
        };
        let original = names.personal.as_ref().map(|_| heard.text.clone());
        if let Some(lm) = self.reader.as_deref_mut() {
            names.terms.resolve(&mut heard.text, before, &self.readings, lm, self.lexicon.as_deref());
        }
        if original.is_some_and(|s| s != heard.text)
            && let Some(p) = names.personal.as_mut()
        {
            // A text-only rewrite may no longer share the alignment's byte offsets.
            p.discard();
        }
        heard.pieces.iter_mut().for_each(|p| p.1 = (p.1 * STEP).min(samples.len()));
        Ok(Some(heard))
    }

    fn prepare(&self, mut names: Vec<Name>) -> Names {
        let terms = if self.reader.is_some() {
            let forms = self.lexicon.as_deref().map_or(&[][..], Lexicon::short_names);
            terms::Terms::prepare(forms, &mut names, &self.readings)
        } else {
            terms::Terms::default()
        };
        let mut names = Names::new(names, &self.readings);
        names.terms = terms;
        names
    }

    fn familiarity(&mut self, words: &[&str]) -> Vec<f32> {
        match &mut self.reader {
            Some(reader) => names::familiarity(words, reader.as_mut()),
            None => vec![0.0; words.len()],
        }
    }

    fn forget(&mut self) {
        self.ear.forget();
        if let Some(reader) = &mut self.reader {
            reader.clear();
        }
    }
}
