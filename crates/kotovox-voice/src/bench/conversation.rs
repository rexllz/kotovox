//! Replay one speaker at a time through the ordinary Enter and hint paths.
//! Compare fixed earlier stock answers with a session that submits its
//! own output. Only the last step of a turn may use its reference.
use super::{
    Scores, audio, decode,
    manifest::{self, Split},
};
use crate::{CliResult, speech::Speech};
use kotovox_core::{
    Converter,
    config::{Config, Paths},
    dictation::Hints,
    lexicon::Lexicon,
    memory::Memory,
    scheme::{Rules, Scheme},
    session::{Key, Session, Surrounding},
};
use kotovox_lm::Llama;
use std::path::PathBuf;

const CONDITIONS: [&str; 5] = ["stock", "unchanged", "fresh", "corrected", "running"];

struct Field {
    session: Session,
    converter: Converter,
}

impl Field {
    fn empty(paths: &Paths) -> CliResult<Self> {
        let dictionary = Lexicon::open(&paths.dictionary()).map_err(|_| "missing dictionary")?;
        let scheme = Scheme::pinyin(dictionary.syllables(), Rules::default());
        let model = Llama::load(&paths.typing_model(), Config::default().threads)
            .map_err(|_| "missing typing model")?;
        let converter = Converter::new(dictionary, scheme, Memory::default(), Box::new(model));
        Ok(Self { session: Session::default(), converter })
    }

    fn hints(&mut self) -> Hints {
        let request = self.session.speech_hints(Surrounding::Known(""), &mut self.converter).request();
        let mut hints = Hints::default();
        for line in request.lines() {
            hints.read(line);
        }
        hints
    }

    fn submit(&mut self, turn: u64, stock: &str, sent: &str) -> usize {
        self.session.note_voice_turn(stock, turn);
        self.session.key(Key::Enter, Surrounding::Known(sent), &mut self.converter);
        self.session.take_feedback().len()
    }
}

// Keep reference text, target annotations and the speaker's identity out of
// this function. A new field sees the same saved words as the corrected
// field but neither its prose nor its temporary vocabulary.
fn compare_turn(
    speech: &mut Speech,
    audio: &[f32],
    untouched: &mut Field,
    corrected: &mut Field,
    running: &mut Field,
) -> CliResult<[String; CONDITIONS.len()]> {
    let input = speech.begin(None);
    let (stock, _) = decode(speech, input, audio, true)?;
    let same = untouched.hints();
    let current = corrected.hints();
    let own = running.hints();
    let saved = Hints::from_memory(&corrected.converter.memory);
    let mut replay = |hints: Hints| -> CliResult<String> {
        if hints == Hints::default() {
            return Ok(stock.clone());
        }
        let input = speech.replay_hints(hints);
        Ok(decode(speech, input, audio, true)?.0)
    };
    let ordinary = replay(same.clone())?;
    let fresh = replay(saved)?;
    let edited = if same == current { ordinary.clone() } else { replay(current)? };
    let live = if same == own { ordinary.clone() } else { replay(own)? };
    Ok([stock, ordinary, fresh, edited, live])
}

fn evaluate(split: Split) -> CliResult {
    let file = PathBuf::from(std::env::var_os("KOTOVOX_CONVERSATION_TSV").ok_or("missing manifest")?);
    let folder = file.parent().ok_or("missing directory")?;
    let source = std::fs::read_to_string(&file).map_err(|_| "cannot read manifest")?;
    let read = |f: &str| audio::read_wav(&folder.join(f));
    let rows = manifest::load(&source, Some(split), false, read)?;
    let paths = Paths::from_env();
    let mut speech = Speech::stock(Paths::from_env())?;
    let mut results: [Scores; CONDITIONS.len()] = Default::default();
    let mut deltas = [[0usize; 3]; CONDITIONS.len()];
    let mut fields = 0;
    let mut changed = 0;
    let mut feedback = 0;
    for group in rows.chunk_by(|a, b| a.field == b.field) {
        let mut untouched = Field::empty(&paths)?;
        let mut corrected = Field::empty(&paths)?;
        let mut running = Field::empty(&paths)?;
        fields += 1;
        for row in group {
            let samples = read(row.file).map_err(|_| "unreadable WAV")?;
            if row.fingerprint != Some(manifest::fingerprint(&samples)) {
                return Err("audio changed after validation".into());
            }
            let texts = compare_turn(&mut speech, &samples, &mut untouched, &mut corrected, &mut running)?;
            let mut stock_errors = 0;
            for (i, (result, text)) in results.iter_mut().zip(&texts).enumerate() {
                let old = result.all.errors.total();
                result.add(row.text, row.target, row.avoid, text, samples.len());
                let errors = result.all.errors.total() - old;
                if i == 0 {
                    stock_errors = errors;
                } else if !row.text.is_empty() {
                    deltas[i][0] += usize::from(text != &texts[0]);
                    deltas[i][1] += usize::from(errors < stock_errors);
                    deltas[i][2] += usize::from(errors > stock_errors);
                }
            }
            // Carry recognition mistakes as well as successes into the
            // next turn. Neither a missing stock answer nor a label can
            // suppress an actual submission in this session.
            let [stock, _, _, _, live] = &texts;
            if !live.is_empty() {
                running.submit(row.line as u64, live, live);
            }
            if !stock.is_empty() && !row.text.is_empty() {
                changed += usize::from(stock != row.text);
                untouched.submit(row.line as u64, stock, stock);
                feedback += corrected.submit(row.line as u64, stock, row.text);
            }
        }
    }
    println!("fields={fields} edited={changed} feedback={feedback}");
    for (i, label) in CONDITIONS.iter().enumerate() {
        println!("{label}");
        results[i].report()?;
        if i > 0 {
            let [changed, better, worse] = deltas[i];
            println!("vs stock changed={changed} better={better} worse={worse}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires KOTOVOX_DATA and KOTOVOX_CONVERSATION_TSV with partitioned WAVs"]
fn development() -> CliResult {
    evaluate(Split::Dev)
}

#[test]
#[ignore = "requires KOTOVOX_DATA and KOTOVOX_CONVERSATION_TSV with partitioned WAVs"]
fn evaluation() -> CliResult {
    evaluate(Split::Test)
}
