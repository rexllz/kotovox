//! The speech model: a Zipformer transducer in ONNX, run in Rust.
//!
//! It has three parts. The *encoder* listens to a whole recording. The *predictor* looks at the
//! last two pieces of text. The *joiner* weighs both and says, for every 40 ms of sound, how
//! likely each next piece of text is. Keeping the parts separate lets [`crate::decode`] ask what
//! else a sound could have been, which a ready-made recognizer does not tell.

use crate::Error;
use crate::decode::Ear;
use crate::features::{BANDS, Features, RATE};
use rten::{Model, ModelOptions, NodeId, RunOptions, ThreadPool, Value};
use rten_tensor::{NdTensor, Tensor, prelude::*};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Samples per step.
pub const STEP: usize = RATE / 25;
/// Index of a piece of text in the model's list.
pub type PieceId = u32;
/// "Nothing new was said here."
pub const BLANK: PieceId = 0;
/// The last two pieces before anything was said. The model was trained with nothing at all in the
/// first place, not even a blank, and it misses first words if it is told otherwise.
pub const BEGINNING: [PieceId; 2] = [PieceId::MAX, BLANK];
/// Entries of the predictor cache. Each holds one vector of [`Sounds::width`] numbers.
const REMEMBERED: usize = 2048;
/// Entries of the habit cache, which are ten times larger.
const HABITS: usize = 192;

/// What a piece of text is, because each kind is weighed differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Control symbols that never become text.
    Control,
    /// One Chinese character.
    Character,
    /// A Latin word, or a part of one.
    Letters,
    /// Punctuation.
    Mark,
    /// A sound of hesitation. It is heard, but it says nothing.
    Filler,
}

/// A unit of text the model can write.
#[derive(Clone, Debug)]
pub struct Piece {
    /// Characters without the word separator.
    pub text: String,
    /// Starts a new word. Always true for Chinese characters.
    pub starts: bool,
    /// How to weigh it.
    pub kind: Kind,
}

impl Piece {
    /// Reads one entry of the model's list, where `▁` starts a word.
    pub fn parse(token: &str) -> Self {
        let text = token.trim_start_matches('▁');
        let kind = match text {
            _ if token.starts_with('<') && token.ends_with('>') => Kind::Control,
            // Only the start of a word. The model writes it before capital letters.
            "" => Kind::Letters,
            "呃" | "嗯" | "um" | "Um" | "uh" | "Uh" => Kind::Filler,
            _ if text.contains(|c: char| c.is_ascii_alphanumeric()) => Kind::Letters,
            _ if text.contains(char::is_alphabetic) => Kind::Character,
            // An apostrophe belongs to its word, as in `don't`.
            "'" | "-" => Kind::Letters,
            _ => Kind::Mark,
        };
        Self { text: text.into(), starts: token.starts_with('▁'), kind }
    }
}

/// What the encoder heard: one vector for every 40 ms.
pub struct Sounds {
    data: Vec<f32>,
    width: usize,
}

impl Sounds {
    /// Wraps vectors of `width` numbers that were computed before.
    pub fn new(data: Vec<f32>, width: usize) -> Self {
        Self { data, width }
    }
    /// The vectors one after another.
    pub fn raw(&self) -> &[f32] {
        &self.data
    }
    /// Number of steps.
    pub fn len(&self) -> usize {
        self.data.len() / self.width.max(1)
    }
    /// Whether nothing was heard at all.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
    fn step(&self, at: usize) -> &[f32] {
        &self.data[at * self.width..][..self.width]
    }
}

struct Part {
    model: Model,
    inputs: Vec<NodeId>,
    output: NodeId,
}

impl Part {
    /// Opens the only file whose name begins and ends as given, preferring an eight-bit one.
    fn open(folder: &Path, start: &str, inputs: &[&str], output: &str, pack: bool) -> Result<Self, Error> {
        let path = find(folder, start, ".onnx")?;
        let fail = |e: &dyn std::fmt::Display| Error(format!("{}: {e}", path.display()));
        let mut options = ModelOptions::with_all_ops();
        options.prepack_weights(pack);
        // SAFETY: the installer replaces model files by renaming, so a mapping never changes.
        let model = unsafe { options.load_mmap(&path) }.map_err(|e| fail(&e))?;
        let node = |name: &str| model.node_id(name).map_err(|e| fail(&e));
        let inputs = inputs.iter().map(|n| node(n)).collect::<Result<_, _>>()?;
        let output = node(output)?;
        Ok(Self { model, inputs, output })
    }

    fn run(&self, values: &[Value], pool: &Arc<ThreadPool>) -> Result<Tensor<f32>, Error> {
        let inputs = self.inputs.iter().copied().zip(values.iter().map(Into::into)).collect();
        let options = RunOptions::default().with_thread_pool(Some(pool.clone()));
        let mut out =
            self.model.run(inputs, &[self.output], Some(options)).map_err(|e| Error(e.to_string()))?;
        out.remove(0).try_into().map_err(|_| Error("the speech model returned another type".into()))
    }
}

fn find(folder: &Path, start: &str, end: &str) -> Result<PathBuf, Error> {
    let fail = |e: std::io::Error| Error(format!("{}: {e}", folder.display()));
    let names =
        std::fs::read_dir(folder).map_err(fail)?.filter_map(|e| e.ok()?.file_name().into_string().ok());
    let mut found: Vec<_> = names.filter(|n| n.starts_with(start) && n.ends_with(end)).collect();
    found.sort_by_key(|n| (!n.contains("int8"), n.clone()));
    let name = found.first().ok_or_else(|| Error(format!("{}: no {start}*{end}", folder.display())))?;
    Ok(folder.join(name))
}

// A missing or reordered entry would silently shift the meaning of every later logit.
fn vocabulary(tokens: &str) -> Result<Vec<Piece>, Error> {
    let mut pieces = Vec::new();
    for (line, text) in tokens.lines().enumerate() {
        let text = text.trim_end();
        if text.is_empty() {
            continue;
        }
        let entry = text.rsplit_once(char::is_whitespace).and_then(|(symbol, number)| {
            let symbol = symbol.trim_end();
            (!symbol.is_empty() && number.parse::<usize>().ok() == Some(pieces.len()))
                .then(|| Piece::parse(symbol))
        });
        pieces.push(entry.ok_or_else(|| Error(format!("invalid speech vocabulary at line {}", line + 1)))?);
    }
    if pieces.first().is_none_or(|p| p.kind != Kind::Control) {
        return Err(Error("the first token must be blank".into()));
    }
    Ok(pieces)
}

/// The three parts and the caches that make asking them cheap.
pub struct Transducer {
    encoder: Part,
    predictor: Part,
    joiner: Part,
    pieces: Vec<Piece>,
    features: Features,
    pool: Arc<ThreadPool>,
    predicted: HashMap<[PieceId; 2], Vec<f32>>,
    habits: HashMap<[PieceId; 2], Vec<f32>>,
}

impl Transducer {
    /// Opens a folder with `encoder*.onnx`, `decoder*.onnx`, `joiner*.onnx` and `tokens.txt`.
    pub fn load(folder: &Path, threads: usize) -> Result<Self, Error> {
        let list = find(folder, "tokens", ".txt")?;
        let tokens = std::fs::read_to_string(&list).map_err(|e| Error(format!("{}: {e}", list.display())))?;
        let pieces = vocabulary(&tokens)?;
        Ok(Self {
            encoder: Part::open(folder, "encoder", &["x", "x_lens"], "encoder_out", false)?,
            predictor: Part::open(folder, "decoder", &["y"], "decoder_out", false)?,
            // The joiner is small and runs 25 times for every second of sound.
            joiner: Part::open(folder, "joiner", &["encoder_out", "decoder_out"], "logit", true)?,
            pieces,
            features: Features::default(),
            pool: Arc::new(ThreadPool::with_num_threads(threads)),
            predicted: HashMap::new(),
            habits: HashMap::new(),
        })
    }

    /// Listens to 16 kHz mono sound.
    pub fn listen(&self, samples: &[f32]) -> Result<Sounds, Error> {
        let rows = self.features.compute(samples);
        let frames = rows.len() / BANDS;
        // The encoder cannot work with less than its own view of the sound.
        if frames < 9 {
            return Ok(Sounds { data: Vec::new(), width: 1 });
        }
        let length = NdTensor::from_data([1], vec![frames as i32]);
        let out = self
            .encoder
            .run(&[NdTensor::from_data([1, frames, BANDS], rows).into(), length.into()], &self.pool)?;
        if out.ndim() != 3 || out.size(0) != 1 || out.size(2) == 0 {
            return Err(Error("expected one sequence of speech encoder frames".into()));
        }
        Ok(Sounds { width: out.size(2), data: out.into_data() })
    }

    // The cache keys are pairs of tokens. Reuse them during previews,
    // then drop them with the rest of the utterance.
    pub(crate) fn forget(&mut self) {
        self.predicted.clear();
        self.habits.clear();
    }

    fn predict(&mut self, last: [PieceId; 2]) -> Result<(), Error> {
        if !self.predicted.contains_key(&last) {
            if self.predicted.len() >= REMEMBERED {
                self.predicted.clear();
            }
            // The model writes "nothing" as -1.
            let input = NdTensor::from_data([1, 2], last.map(|p| p as i32).to_vec());
            let out = self.predictor.run(&[input.into()], &self.pool)?.into_data();
            self.predicted.insert(last, out);
        }
        Ok(())
    }

    fn next(&mut self, sounds: &Sounds, at: usize, lasts: &[[PieceId; 2]]) -> Result<Vec<f32>, Error> {
        let mut heard = Vec::with_capacity(lasts.len() * sounds.width);
        let mut read = Vec::with_capacity(lasts.len() * sounds.width);
        let step = sounds.step(at);
        for last in lasts {
            // Copy each prediction before the next lookup can evict it.
            self.predict(*last)?;
            heard.extend_from_slice(step);
            read.extend_from_slice(&self.predicted[last]);
        }
        let mut out = self.join(heard, read, lasts.len())?;
        out.chunks_exact_mut(self.pieces.len()).for_each(|row| normalize(row, None));
        Ok(out)
    }

    /// The model picked these habits up from its training text, and they get in the way of a
    /// better reader of text.
    fn habit(&mut self, last: [PieceId; 2]) -> Result<&[f32], Error> {
        if !self.habits.contains_key(&last) {
            if self.habits.len() >= HABITS {
                self.habits.clear();
            }
            self.predict(last)?;
            let read = self.predicted[&last].clone();
            let mut row = self.join(vec![0.0; read.len()], read, 1)?;
            normalize(&mut row, Some(BLANK as usize));
            self.habits.insert(last, row);
        }
        Ok(&self.habits[&last])
    }

    fn join(&self, heard: Vec<f32>, read: Vec<f32>, rows: usize) -> Result<Vec<f32>, Error> {
        if rows == 0 || heard.is_empty() || heard.len() != read.len() || !heard.len().is_multiple_of(rows) {
            return Err(Error("incompatible speech encoder and predictor widths".into()));
        }
        let width = heard.len() / rows;
        let input = |data| NdTensor::from_data([rows, width], data).into();
        let out = self.joiner.run(&[input(heard), input(read)], &self.pool)?;
        if out.shape().last() != Some(&self.pieces.len()) || out.len() != rows * self.pieces.len() {
            return Err(Error("speech joiner output does not match the vocabulary".into()));
        }
        Ok(out.into_data())
    }
}

/// One recording and the model that listens to it.
pub struct Listening<'a> {
    /// The model.
    pub model: &'a mut Transducer,
    /// What it heard.
    pub sounds: &'a Sounds,
}

impl Ear for Listening<'_> {
    fn pieces(&self) -> &[Piece] {
        &self.model.pieces
    }
    fn steps(&self) -> usize {
        self.sounds.len()
    }
    fn next(&mut self, at: usize, lasts: &[[PieceId; 2]]) -> Result<Vec<f32>, Error> {
        self.model.next(self.sounds, at, lasts)
    }
    fn habit(&mut self, last: [PieceId; 2]) -> Result<&[f32], Error> {
        self.model.habit(last)
    }
}

/// The largest value. Written with fixed lanes, because a plain fold is not vectorized.
pub(crate) fn peak(row: &[f32]) -> f32 {
    let mut lanes = [f32::NEG_INFINITY; 16];
    let chunks = row.chunks_exact(16);
    let rest = chunks.remainder().iter().copied().fold(f32::NEG_INFINITY, f32::max);
    for chunk in chunks {
        for (lane, &v) in lanes.iter_mut().zip(chunk) {
            *lane = if v > *lane { v } else { *lane };
        }
    }
    lanes.into_iter().fold(rest, f32::max)
}

/// Turns scores into log probabilities, optionally without one of them.
fn normalize(row: &mut [f32], without: Option<usize>) {
    if let Some(i) = without {
        row[i] = f32::NEG_INFINITY;
    }
    let top = peak(row);
    // Anything this far below the best adds less than a rounding error, even 5,000 times.
    let floor = top - 20.0;
    let mut sum = 0.0;
    for chunk in row.chunks(16) {
        if peak(chunk) > floor {
            sum += chunk.iter().map(|v| (v - top).exp()).sum::<f32>();
        }
    }
    let total = top + sum.ln();
    row.iter_mut().for_each(|v| *v -= total);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_ids_preserve_logit_positions() {
        let parsed = vocabulary("<blk> 0\r\n\n甲\t1\n▁  2  \n").unwrap();
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[1].text, "甲");
        assert!(parsed[2].starts);
        for bad in ["", "甲 0", "<blk> 0\n甲", "<blk> 0\n甲 0", "<blk> 0\n甲 2", "<blk> 0\n 1"] {
            assert!(vocabulary(bad).is_err());
        }
    }

    #[test]
    #[ignore = "requires the pinned X-ASR files under KOTOVOX_DATA/voice"]
    fn evicting_a_prediction_mid_frame_preserves_all_scores() {
        let data = std::env::var_os("KOTOVOX_DATA").expect("set KOTOVOX_DATA to a trusted installation");
        let mut model = Transducer::load(&Path::new(&data).join("voice"), 2).unwrap();
        let sounds = model.listen(&vec![0.; RATE]).unwrap();
        let lasts = [BEGINNING, [BLANK, 1], BEGINNING];
        let expected = model.next(&sounds, 0, &lasts).unwrap();
        assert_eq!(expected.len(), model.pieces.len() * lasts.len());
        assert!(expected.iter().all(|p| p.is_finite()));
        model.predicted.remove(&lasts[1]);
        for i in 1..REMEMBERED {
            model.predicted.insert([i as PieceId, 0], Vec::new());
        }
        assert_eq!(model.predicted.len(), REMEMBERED);
        assert_eq!(model.next(&sounds, 0, &lasts).unwrap(), expected);
        assert_eq!(model.predicted.len(), 2);
        let habit = model.habit(lasts[1]).unwrap().to_vec();
        assert!(!model.habits.is_empty());
        model.forget();
        assert!(model.predicted.is_empty() && model.habits.is_empty());
        assert_eq!(model.next(&sounds, 0, &lasts).unwrap(), expected);
        assert_eq!(model.habit(lasts[1]).unwrap(), habit);
        assert!(model.join(vec![0.; 4], vec![0.; 3], 1).is_err());
        model.pieces.pop();
        assert!(model.next(&sounds, 0, &lasts).is_err());
    }

    #[test]
    fn pieces_know_what_they_are() {
        let kind = |t: &str| Piece::parse(t).kind;
        assert_eq!([kind("<blk>"), kind("<unk>")], [Kind::Control; 2]);
        assert_eq!([kind("▁的"), kind("▁呃")], [Kind::Character, Kind::Filler]);
        assert_eq!([kind("▁func"), kind("tion"), kind("'"), kind("▁")], [Kind::Letters; 4]);
        assert_eq!([kind("▁，"), kind("."), kind("▁?")], [Kind::Mark; 3]);
        assert!(Piece::parse("▁func").starts && !Piece::parse("tion").starts);
    }

    #[test]
    fn normalized_scores_are_probabilities() {
        let mut row: Vec<f32> = (0..100).map(|i| (i % 17) as f32 * 0.3 - 2.0).collect();
        let reference = row.iter().map(|v| v.exp()).sum::<f32>().ln();
        let first = row[0] - reference;
        assert_eq!(peak(&row), row.iter().copied().fold(f32::MIN, f32::max));
        normalize(&mut row, None);
        assert!((row[0] - first).abs() < 1e-4);
        assert!((row.iter().map(|v| v.exp()).sum::<f32>() - 1.0).abs() < 1e-4);
        normalize(&mut row, Some(3));
        assert_eq!(row[3], f32::NEG_INFINITY);
        assert!((row.iter().map(|v| v.exp()).sum::<f32>() - 1.0).abs() < 1e-4);
    }
}
