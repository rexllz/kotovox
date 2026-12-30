//! Finds the text the speaker meant.
//!
//! A speech model writes down what it hears, and that is often not what was meant. People say
//! "um", start a word twice and use names the model has never seen, and half of all Chinese
//! mistakes are another character with the same sound. Fixing the finished text later is hard,
//! because by then nobody knows what else the sound could have been.
//!
//! So everything is decided at once, while listening. A *guess* explains the sound so far and is
//! judged twice. *Heard* says how well its pieces fit the sound. *Meant* says how well its text
//! reads after what is already on the screen, minus a price for every difference between the two:
//! a hesitation left out, a fragment said twice, a name that only sounds like what was heard.
//! Nothing is ever replaced because a rule says so. It has to read better, by enough to pay.

use crate::Error;
use crate::names::Names;
use crate::page::{Page, Place, START};
use crate::transducer::{BEGINNING, BLANK, Kind, Piece, PieceId, peak};
use kotovox_core::sound::Readings;

/// What the search asks a speech model about one recording.
pub trait Ear {
    /// All units of text it can write.
    fn pieces(&self) -> &[Piece];
    /// The number of steps in the recording.
    fn steps(&self) -> usize;
    /// For each pair of last pieces, the log probability of every next piece at one step.
    fn next(&mut self, at: usize, lasts: &[[PieceId; 2]]) -> Result<Vec<f32>, Error>;
    /// The same without listening: what it expects from habit alone.
    fn habit(&mut self, last: [PieceId; 2]) -> Result<&[f32], Error>;
}

/// How one kind of text is judged.
#[derive(Clone, Copy, Debug)]
pub struct Pull {
    /// How much the language model counts.
    pub reader: f32,
    /// How much of the speech model's own reading habits is taken away.
    pub habit: f32,
    /// A reward for every piece, or the other two would favor short text.
    pub piece: f32,
}

/// The balance between all kinds of evidence, in natural logs. The defaults were found on a
/// development set, see `docs/benchmarks.md`.
#[derive(Clone, Debug)]
pub struct Weights {
    /// Keep hesitation tokens and repeated speech in the transcript.
    pub verbatim: bool,
    /// Guesses kept after every step.
    pub width: usize,
    /// Pieces tried for each guess.
    pub choices: usize,
    /// Pieces this much less likely than the best are not tried.
    pub reach: f32,
    /// Chinese characters.
    pub han: Pull,
    /// Latin words.
    pub latin: Pull,
    /// Punctuation.
    pub mark: Pull,
    /// The share of what the speech model alone would write that every guess has to explain.
    /// The language model takes points for every word, so without this, saying nothing at all
    /// wins when a recording is bad.
    pub coverage: f32,
    /// What an expected name is worth, whatever the language model thinks of it.
    pub name: f32,
    /// The price for hearing a name completely wrong. A tenth of it wrong costs a tenth.
    pub misheard: f32,
    /// The log-score change per unit of learned context agreement.
    pub context: f32,
    /// How much more it costs to mishear a word that is generally known, see [`crate::names::Name::known`].
    pub known: f32,
    /// The price for each Chinese character that is taken for a part of a Latin name.
    pub foreign: f32,
    /// What it is worth that a Chinese word is one the user prefers. The language model judges
    /// such words too, so this only tips the balance between words that sound alike.
    pub preferred: f32,
    /// The same for the spelling of a well-known name, such as "GitHub" for "github".
    pub spelling: f32,
    /// The price for taking an ordinary character for a hesitation.
    pub hesitation: f32,
    /// The price for taking a repetition for a false start.
    pub repeated: f32,
    /// The same if the speaker paused in between.
    pub restarted: f32,
    /// The price for hearing a pause without writing a comma.
    pub pause: f32,
}

impl Weights {
    /// For a computer without a language model. Everything rests on the sound then.
    pub fn unread() -> Self {
        let none = Pull { reader: 0.0, habit: 0.0, piece: 0.0 };
        Self { han: none, latin: none, mark: none, ..Self::default() }
    }
}

impl Default for Weights {
    fn default() -> Self {
        Self {
            verbatim: false,
            width: 8,
            choices: 8,
            reach: 5.0,
            han: Pull { reader: 0.4, habit: 0.2, piece: 1.0 },
            latin: Pull { reader: 0.2, habit: 0.2, piece: 0.4 },
            mark: Pull { reader: 0.4, habit: 0.2, piece: 0.0 },
            coverage: 0.7,
            name: -1.5,
            misheard: 12.0,
            context: 2.0,
            known: 0.5,
            foreign: 2.0,
            preferred: 1.0,
            spelling: 1.0,
            hesitation: 1.5,
            repeated: 2.5,
            restarted: 1.5,
            pause: 1.0,
        }
    }
}

/// Everything known about the speaker and the moment.
pub struct Circumstances<'a> {
    /// How Chinese characters are read.
    pub readings: &'a Readings,
    /// Names to expect.
    pub names: &'a mut Names,
    /// The balance of evidence.
    pub weights: &'a Weights,
}

#[derive(Clone, Debug)]
struct Guess {
    last: [PieceId; 2],
    heard: f32,
    meant: f32,
    place: Place,
    step: usize,
    /// Pieces heard so far, whether or not they became text.
    pieces: usize,
    /// The last word is finished, so no piece may continue it.
    closed: bool,
    /// The speaker hesitated just now, so a comma may only be a pause.
    hesitant: bool,
}

impl Guess {
    fn total(&self) -> f32 {
        self.heard + self.meant
    }
}

/// The share of the evidence for a word that is left one step later.
const KEPT: f32 = 0.7;
/// Something was certainly said when so much speaks against silence, in natural logs. Noise hardly
/// ever gets above 0.7, and the clearest word of a recording hardly ever stays below 2.5.
const CERTAIN: f32 = 1.0;
/// Chances below this are not worth keeping.
const FORGOTTEN: f32 = 1e-3;

/// What the speech model would write without any help.
///
/// In unclear speech, it can seem likely at every single moment that nothing is said, and still
/// be certain that something was said by now. So the evidence is added up. Otherwise whole
/// sentences would be lost, only because each of their words could have been another one.
///
/// Noise leaves some doubt at every moment too, and it never ends, while a word is over soon. So
/// evidence is also forgotten soon. Otherwise a pause would only have to be long enough to be
/// filled with invented words.
struct Alone {
    last: [PieceId; 2],
    pieces: usize,
    /// Strongest evidence at any acoustic emission in this window.
    strongest: f32,
    /// What speaks against silence since the last piece, in natural logs.
    evidence: f32,
    /// What could have been said since then, and how likely that is.
    maybe: Vec<(PieceId, f32)>,
}

impl Alone {
    fn new() -> Self {
        Self { last: BEGINNING, pieces: 0, strongest: 0.0, evidence: 0.0, maybe: Vec::new() }
    }

    /// A sustained sound can send the transducer into a loop. Require
    /// every character to be the same, no strong emission anywhere and
    /// more than twice as many pieces as the acoustic path can support.
    fn weak_loop(&self, heard: &Heard) -> bool {
        const MIN_RUN: usize = 6;
        const STRONG: f32 = 2.5;
        let n = heard.pieces.len();
        if n < MIN_RUN || n <= self.pieces * 2 || self.strongest >= STRONG {
            return false;
        }
        let mut chars = heard.text.chars();
        let Some(first) = chars.next() else { return false };
        first.is_alphabetic() && heard.text.len() == n * first.len_utf8() && chars.all(|c| c == first)
    }

    fn hear(&mut self, row: &[f32], choices: &[PieceId]) {
        let silent = (-self.evidence).exp();
        self.maybe.retain_mut(|m| {
            m.1 *= KEPT;
            m.1 > FORGOTTEN
        });
        for &piece in choices {
            let more = silent * row[piece as usize].exp();
            match self.maybe.iter_mut().find(|m| m.0 == piece) {
                Some(m) => m.1 += more,
                None => self.maybe.push((piece, more)),
            }
        }
        self.evidence = self.evidence * KEPT - row[BLANK as usize];
        if self.evidence > CERTAIN {
            if let Some(best) = self.maybe.iter().max_by(|a, b| a.1.total_cmp(&b.1)) {
                self.strongest = self.strongest.max(self.evidence);
                self.last = [self.last[1], best.0];
                self.pieces += 1;
            }
            self.evidence = 0.0;
            self.maybe.clear();
        }
    }
}

/// How a guess got where it is. `place` and `meant` are from before the piece was added.
#[derive(Clone, Debug)]
struct Step {
    back: usize,
    piece: PieceId,
    at: usize,
    place: Place,
    meant: f32,
    /// This text was changed already and is not looked at again.
    settled: bool,
}

/// Longest false start, in characters.
const FRAGMENT: usize = 8;
/// Longest name, in pieces.
const NAME: usize = 9;
/// Hesitations that some speech models spell, because they have no piece for them. None of these
/// is ever anything else, unlike "mm" or "er".
const SPELLED: [&str; 6] = ["uh", "um", "uhm", "hm", "hmm", "erm"];

fn is_mark(c: char) -> bool {
    "，。！？：；、,.!?:;".contains(c)
}
fn is_soft(c: char) -> bool {
    "，、,".contains(c)
}
fn is_han(c: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&c)
}
/// Whether a Latin word after this character needs a space.
fn spaced(c: char) -> bool {
    c.is_ascii_alphanumeric() || ",.?!:;".contains(c)
}

struct Search<'a, 'p> {
    ear: &'a mut dyn Ear,
    page: &'a mut Page<'p>,
    about: Circumstances<'a>,
    alone: Alone,
    steps: Vec<Step>,
    chars: Vec<char>,
    likely: Vec<f32>,
}

/// Text, and when each piece of it was heard.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// What was said.
    pub text: String,
    /// Where each piece of the text begins, in bytes, and the step when it was heard.
    pub pieces: Vec<(usize, usize)>,
}

/// Writes down the most convincing guess.
pub fn decode(ear: &mut dyn Ear, page: &mut Page<'_>, about: Circumstances<'_>) -> Result<Heard, Error> {
    Ok(decode_until(ear, page, about, &|| false)?.unwrap_or_default())
}

pub(crate) fn decode_until(
    ear: &mut dyn Ear,
    page: &mut Page<'_>,
    about: Circumstances<'_>,
    stop: &dyn Fn() -> bool,
) -> Result<Option<Heard>, Error> {
    let first = Step { back: 0, piece: BLANK, at: 0, place: START, meant: 0.0, settled: true };
    let mut search = Search {
        ear,
        page,
        about,
        alone: Alone::new(),
        steps: vec![first],
        chars: Vec::new(),
        likely: Vec::new(),
    };
    let start = Guess {
        last: BEGINNING,
        heard: 0.0,
        meant: 0.0,
        place: START,
        step: 0,
        pieces: 0,
        closed: false,
        hesitant: false,
    };
    let mut beam = vec![start];
    for at in 0..search.ear.steps() {
        // Stop only between frames, after all outstanding scores have been read.
        if stop() {
            return Ok(None);
        }
        beam = search.advance(at, beam)?;
    }
    // Noise sounds a little like everything, and only has to last long enough to be taken for a
    // word. But if something was certainly said, then nothing at all is no answer.
    if search.alone.pieces == 0 {
        return Ok(Some(Heard::default()));
    }
    let answers = |g: &Guess| g.pieces > 0;
    let best = beam.iter().max_by(|a, b| answers(a).cmp(&answers(b)).then(a.total().total_cmp(&b.total())));
    let Some(best) = best else { return Ok(Some(Heard::default())) };
    let mut result = search.answer(best);
    let quantities = &search.about.names.quantities;
    // Neither cue can prune a later word. Compare complete near-ties
    // against the same original answer and never stack unrelated bonuses.
    let options = search
        .about
        .names
        .personal
        .as_ref()
        .map(|p| p.options(&result, search.about.readings))
        .unwrap_or_default();
    if quantities.relevant(&result.text) || !options.is_empty() {
        let mut gain = 0.;
        let mut winner = None;
        for other in &beam {
            let gap = best.total() - other.total();
            if !answers(other) || other.place == best.place || gap >= crate::quantities::CEILING {
                continue;
            }
            let alternative = search.page.between(START, other.place);
            let unit = quantities.bonus(&result.text, &alternative, search.about.readings, || {
                search.page.contrast(best.place, other.place)
            });
            let bonus = options
                .iter()
                .filter(|(text, _)| *text == alternative)
                .map(|(_, bonus)| *bonus)
                .fold(unit, f32::max);
            if bonus - gap > gain {
                gain = bonus - gap;
                winner = Some(other);
            }
        }
        if let Some(winner) = winner {
            result = search.answer(winner);
        }
    }
    quantities.render(&mut result);
    if search.alone.weak_loop(&result) {
        return Ok(Some(Heard::default()));
    }
    Ok(Some(result))
}

impl Search<'_, '_> {
    fn answer(&self, best: &Guess) -> Heard {
        let text = self.page.between(START, best.place);
        let mut way = Vec::new();
        let mut step = best.step;
        while step != 0 {
            way.push(step);
            step = self.steps[step].back;
        }
        way.reverse();
        if text.is_empty() {
            // Somebody who says nothing but "hm" means it.
            return self.literally(&way);
        }
        let bytes: Vec<usize> = text.char_indices().map(|(i, _)| i).chain([text.len()]).collect();
        let begin = |place| bytes[self.page.depth(place).min(bytes.len() - 1)];
        let pieces = way.iter().map(|&s| &self.steps[s]).map(|s| (begin(s.place), s.at)).collect();
        Heard { text, pieces }
    }
}

impl Search<'_, '_> {
    fn advance(&mut self, at: usize, mut beam: Vec<Guess>) -> Result<Vec<Guess>, Error> {
        let weights = self.about.weights;
        // Many guesses end in the same two pieces, and the speech model looks at nothing else.
        let mut lasts: Vec<[PieceId; 2]> = Vec::with_capacity(beam.len());
        let rows: Vec<usize> = beam
            .iter()
            .map(|g| {
                lasts.iter().position(|l| *l == g.last).unwrap_or_else(|| {
                    lasts.push(g.last);
                    lasts.len() - 1
                })
            })
            .collect();
        let alone = lasts.iter().position(|l| *l == self.alone.last).unwrap_or(lasts.len());
        if alone == lasts.len() {
            lasts.push(self.alone.last);
        }
        let scores = self.ear.next(at, &lasts)?;
        let size = self.ear.pieces().len();
        let row = |i: usize| &scores[i * size..][..size];
        let choices: Vec<_> = (0..lasts.len()).map(|i| self.choose(row(i))).collect();
        self.alone.hear(row(alone), &choices[alone]);
        if choices.iter().all(Vec::is_empty) {
            beam.iter_mut().zip(&rows).for_each(|(g, &r)| g.heard += row(r)[BLANK as usize]);
            return Ok(beam);
        }
        let places: Vec<Place> = beam.iter().map(|g| g.place).collect();
        self.page.make_room(weights.width * 16, &places);
        let open: Vec<bool> =
            beam.iter().zip(&rows).map(|(g, &r)| choices[r].is_empty() || self.page.open(g.place)).collect();
        self.page.read();

        let mut next: Vec<(usize, PieceId, f32, f32)> = Vec::new();
        for (i, (guess, &r)) in beam.iter().zip(&rows).enumerate() {
            next.push((i, BLANK, guess.heard + row(r)[BLANK as usize], guess.meant));
            if !choices[r].is_empty() && open[i] {
                self.extend(i, guess, &choices[r], row(r), &mut next)?;
            }
        }
        next.sort_by(|a, b| (b.2 + b.3).total_cmp(&(a.2 + a.3)));
        next.truncate(weights.width * 3);

        let mut new: Vec<Guess> = Vec::with_capacity(weights.width * 4);
        for (from, piece, heard, meant) in next {
            let old = &beam[from];
            if piece == BLANK {
                merge(&mut new, Guess { heard, meant, ..old.clone() }, weights.width);
                continue;
            }
            let place = self.write(old.place, piece);
            let step = self.steps.len();
            let kind = self.ear.pieces()[piece as usize].kind;
            let guess = Guess {
                last: [old.last[1], piece],
                heard,
                meant,
                place,
                step,
                pieces: old.pieces + 1,
                closed: false,
                hesitant: kind == Kind::Filler || kind == Kind::Mark && old.hesitant,
            };
            if merge(&mut new, guess, weights.width) {
                let (place, meant) = (old.place, old.meant);
                self.steps.push(Step { back: old.step, piece, at, place, meant, settled: false });
            }
        }
        self.read_words(&mut new, at);
        let mut more = Vec::new();
        for guess in &new {
            if guess.step == 0 || self.steps[guess.step].at != at {
                continue;
            }
            if !self.about.weights.verbatim {
                self.leave_out(guess, &mut more);
                self.start_over(guess, &mut more);
            }
            self.recognize(guess, &mut more);
        }
        for guess in more {
            merge(&mut new, guess, usize::MAX);
        }
        new.sort_by(|a, b| b.total().total_cmp(&a.total()));
        // One piece more or less is only a matter of timing.
        let least = (self.alone.pieces as f32 * weights.coverage) as usize;
        let enough = |g: &Guess| g.pieces + 1 >= least;
        if new.iter().any(enough) {
            new.retain(enough);
        }
        new.truncate(weights.width);
        Ok(new)
    }

    /// The pieces worth trying at one step.
    fn choose(&self, row: &[f32]) -> Vec<PieceId> {
        let weights = self.about.weights;
        let floor = peak(row) - weights.reach;
        let mut found: Vec<PieceId> = Vec::new();
        for (chunk, start) in row.chunks(16).zip((0..).step_by(16)) {
            if peak(chunk) > floor {
                found.extend((start..).zip(chunk).filter(|(_, v)| **v > floor).map(|(i, _)| i as PieceId));
            }
        }
        found.retain(|&p| self.ear.pieces()[p as usize].kind != Kind::Control);
        if found.len() > weights.choices {
            let by = |a: &PieceId, b: &PieceId| row[*b as usize].total_cmp(&row[*a as usize]);
            found.select_nth_unstable_by(weights.choices, by);
            found.truncate(weights.choices);
        }
        found
    }

    fn extend(
        &mut self,
        from: usize,
        guess: &Guess,
        choices: &[PieceId],
        row: &[f32],
        out: &mut Vec<(usize, PieceId, f32, f32)>,
    ) -> Result<(), Error> {
        let weights = self.about.weights;
        let last = self.page.last(guess.place);
        self.chars.clear();
        for &p in choices {
            let piece = &self.ear.pieces()[p as usize];
            let space = piece.kind == Kind::Letters && piece.starts && spaced(last);
            self.chars.push(if space { ' ' } else { piece.text.chars().next().unwrap_or(' ') });
        }
        if self.page.is_read() {
            self.page.likely(guess.place, &self.chars, &mut self.likely);
        } else {
            self.likely.clear();
            self.likely.resize(choices.len(), 0.0);
        }
        let habit = self.ear.habit(guess.last)?;
        // Copied, because the pieces and the habits belong to the same model.
        let habits: Vec<f32> = choices.iter().map(|&p| habit[p as usize]).collect();
        for ((&p, likely), habit) in choices.iter().zip(&self.likely).zip(habits) {
            let piece = &self.ear.pieces()[p as usize];
            let (pull, written) = match piece.kind {
                Kind::Letters if guess.closed && !piece.starts => continue,
                Kind::Letters => (weights.latin, !piece.text.is_empty() || spaced(last)),
                Kind::Mark => (weights.mark, !is_mark(last) && guess.place != START),
                Kind::Filler => (weights.han, false),
                Kind::Character | Kind::Control => (weights.han, true),
            };
            let heard = guess.heard + row[p as usize] + pull.piece - pull.habit * habit;
            let meant = guess.meant + if written { pull.reader * likely } else { 0.0 };
            out.push((from, p, heard, meant));
        }
        Ok(())
    }

    /// Adds a piece to the text.
    fn write(&mut self, place: Place, piece: PieceId) -> Place {
        let piece = &self.ear.pieces()[piece as usize];
        let last = self.page.last(place);
        match piece.kind {
            Kind::Control => place,
            Kind::Filler if !self.about.weights.verbatim => place,
            // One pause gets one mark. The end of a sentence is stronger than a comma.
            Kind::Mark if place == START => place,
            Kind::Mark if is_mark(last) => {
                let c = piece.text.chars().next().unwrap_or('，');
                if is_soft(last) && !is_soft(c) { self.page.write(self.page.parent(place), c) } else { place }
            }
            kind => {
                let space = (kind == Kind::Letters || kind == Kind::Filler && piece.text.is_ascii())
                    && piece.starts
                    && spaced(last);
                let place = if space { self.page.write(place, ' ') } else { place };
                piece.text.chars().fold(place, |at, c| self.page.write(at, c))
            }
        }
    }

    /// Judges the remaining letters of new Latin pieces. Only the first was known before.
    fn read_words(&mut self, guesses: &mut [Guess], at: usize) {
        let new = guesses.iter_mut().filter(|g| {
            let step = &self.steps[g.step];
            step.at == at && self.ear.pieces()[step.piece as usize].kind == Kind::Letters
        });
        let reader = self.about.weights.latin.reader;
        let mut words: Vec<_> = new.map(|g| (self.steps[g.step].place, 1, reader, g)).collect();
        judge(self.page, &mut words, &mut self.likely);
    }

    /// A guess that goes on from an earlier place at a price.
    fn revise(&mut self, guess: &Guess, step: usize, place: Place, price: f32) -> Guess {
        let old = self.steps[step].clone();
        let meant = old.meant - price;
        self.steps.push(Step { settled: true, ..old });
        Guess { meant, place, step: self.steps.len() - 1, ..guess.clone() }
    }

    /// Hesitations that were heard as a word, and commas that were only a pause.
    fn leave_out(&mut self, guess: &Guess, out: &mut Vec<Guess>) {
        let weights = self.about.weights;
        let step = self.steps[guess.step].clone();
        let mut hesitant = guess.clone();
        let mut before = step.back;
        match self.ear.pieces()[step.piece as usize].kind {
            Kind::Filler => {}
            Kind::Letters => {
                let Some(begin) = self.spelled(guess) else { return };
                let Step { back, place, meant, .. } = self.steps[begin];
                before = back;
                // All letters stay on record, in case nothing else was said.
                self.steps.push(Step { settled: true, place, meant, ..step });
                let step = self.steps.len() - 1;
                hesitant = Guess { meant, place, step, hesitant: true, closed: true, ..guess.clone() };
                out.push(hesitant.clone());
            }
            Kind::Character if self.about.readings.get(self.page.last(guess.place)) == Some(b"e") => {
                hesitant = self.revise(guess, guess.step, step.place, weights.hesitation);
                hesitant.hesitant = true;
                out.push(hesitant.clone());
            }
            Kind::Mark if guess.place != step.place => {
                let soft = is_soft(self.page.last(guess.place));
                if guess.hesitant || soft {
                    let price = if guess.hesitant { 0.0 } else { weights.pause };
                    out.push(self.revise(guess, guess.step, step.place, price));
                }
                return;
            }
            _ => return,
        }
        // The comma before a hesitation is part of it.
        if hesitant.place != START
            && is_soft(self.page.last(hesitant.place))
            && self.steps[before].place == self.page.parent(hesitant.place)
        {
            out.push(self.revise(&hesitant, before, self.steps[before].place, 0.0));
        }
    }

    /// The step where the last word began, if that word is a hesitation.
    fn spelled(&self, guess: &Guess) -> Option<usize> {
        if !matches!(self.page.last(guess.place), 'h' | 'm' | 'H' | 'M') {
            return None;
        }
        let mut at = guess.step;
        loop {
            let step = &self.steps[at];
            let piece = &self.ear.pieces()[step.piece as usize];
            if step.settled || piece.kind != Kind::Letters {
                return None;
            }
            if piece.starts {
                let word = self.page.between(step.place, guess.place);
                return SPELLED.iter().any(|s| s.eq_ignore_ascii_case(word.trim_start())).then_some(at);
            }
            at = step.back;
        }
    }

    /// Fragments that were said twice, like "I want, I want to".
    fn start_over(&mut self, guess: &Guess, out: &mut Vec<Guess>) {
        let weights = self.about.weights;
        let step = &self.steps[guess.step];
        if !matches!(self.ear.pieces()[step.piece as usize].kind, Kind::Character | Kind::Letters) {
            return;
        }
        // The text backwards, and the place after each character.
        let mut tail = [(' ', START); 2 * FRAGMENT + 2];
        let mut size = 0;
        let mut at = guess.place;
        while at != START && size < tail.len() {
            tail[size] = (self.page.last(at), at);
            size += 1;
            at = self.page.parent(at);
        }
        let tail = &tail[..size];
        let letter = |i: usize| tail.get(i).is_some_and(|t| t.0.is_ascii_alphanumeric());
        for n in 1..=FRAGMENT.min(size / 2) {
            let gap = tail[n..].iter().take_while(|t| t.0 == ' ' || is_soft(t.0)).count();
            let first = n + gap;
            if gap > 2
                || first + n > size
                || tail[..n].iter().map(|t| t.0).ne(tail[first..first + n].iter().map(|t| t.0))
            {
                continue;
            }
            // Whole words only.
            if tail[n - 1].0 == ' ' || letter(n - 1) && (letter(n) || letter(first + n)) {
                continue;
            }
            let end = tail[first].1;
            let mut back = guess.step;
            while back != 0 && self.steps[back].place != end {
                if self.steps[back].settled {
                    back = 0;
                    break;
                }
                back = self.steps[back].back;
            }
            if back == 0 {
                continue;
            }
            let paused = tail[n..first].iter().any(|t| is_soft(t.0)) || guess.hesitant;
            let price = if paused { weights.restarted } else { weights.repeated };
            let mut again = self.revise(guess, back, end, price);
            again.closed = letter(0);
            out.push(again);
        }
    }

    /// Names that sound like the last few pieces.
    fn recognize(&mut self, guess: &Guess, out: &mut Vec<Guess>) {
        let weights = self.about.weights;
        if self.about.names.list().is_empty() {
            return;
        }
        let mut open = Vec::new();
        let mut at = guess.step;
        for _ in 0..NAME {
            let step = self.steps[at].clone();
            let piece = &self.ear.pieces()[step.piece as usize];
            if step.settled || !matches!(piece.kind, Kind::Character | Kind::Letters) {
                break;
            }
            if piece.starts {
                let text = self.page.between(step.place, guess.place);
                // Nobody knows how this sounds, so it cannot be a part of any name.
                if text.chars().any(|c| !c.is_ascii() && self.about.readings.get(c).is_none()) {
                    break;
                }
                let sounds = self.about.readings.sounds(&text);
                let han = text.chars().filter(|c| is_han(*c)).count() as f32;
                let cue = std::cell::OnceCell::new();
                let found = self.about.names.in_context(&sounds, &text, || {
                    cue.get_or_init(|| self.page.features(step.place)).as_ref()
                });
                for m in found {
                    let name = &self.about.names.list()[m.name];
                    let mut spelling = name.text.as_str();
                    let mut price = weights.misheard * m.difference - name.weight;
                    if !m.same && name.partial(&text, |prefix| self.page.follows(step.place, prefix)) {
                        continue;
                    }
                    if !name.ranks.is_empty() && (!m.same || name.reversible()) {
                        let cue = cue.get_or_init(|| self.page.features(step.place));
                        let Some((choice, margin, distance)) = name.contextual(
                            &text,
                            &sounds,
                            self.about.readings,
                            cue.as_ref(),
                            &self.about.names.topics,
                        ) else {
                            continue;
                        };
                        spelling = choice;
                        price += weights.misheard * (distance - m.difference).max(0.0);
                        price -= weights.context * margin;
                    }
                    let (latin, judged) = (spelling.is_ascii(), spelling == name.text && name.is_readable());
                    if latin {
                        price += weights.foreign * han;
                        if m.difference > 0.0 {
                            price += weights.known * name.known;
                        }
                    } else if m.difference > 0.0 {
                        continue;
                    }
                    price -= match (judged, latin) {
                        (false, _) => weights.name,
                        (true, false) => weights.preferred,
                        (true, true) => weights.spelling,
                    };
                    let mut place = step.place;
                    if latin && spaced(self.page.last(place)) {
                        place = self.page.write(place, ' ');
                    }
                    place = spelling.chars().fold(place, |p, c| self.page.write(p, c));
                    let mut named = self.revise(guess, at, place, price);
                    named.closed = latin;
                    let mut pull = if latin { weights.latin.reader } else { weights.han.reader };
                    if judged && m.same && pull > 0.0 {
                        // Both spellings sound the same, so all that counts is how well they read.
                        named.meant = guess.meant - price - (guess.meant - step.meant) / pull;
                        pull = 1.0;
                    }
                    if judged {
                        open.push((step.place, pull, named));
                    } else {
                        out.push(named);
                    }
                }
            }
            at = step.back;
        }
        let mut names: Vec<_> = open.iter_mut().map(|(from, pull, g)| (*from, 0, *pull, g)).collect();
        judge(self.page, &mut names, &mut self.likely);
        out.extend(open.into_iter().map(|r| r.2));
    }

    /// Every piece that was heard, as it was heard.
    fn literally(&self, way: &[usize]) -> Heard {
        let mut all = Heard::default();
        for step in way.iter().map(|&s| &self.steps[s]) {
            let piece = &self.ear.pieces()[step.piece as usize];
            if piece.kind != Kind::Mark {
                if piece.starts && piece.text.is_ascii() && all.text.chars().next_back().is_some_and(spaced) {
                    all.text.push(' ');
                }
                all.pieces.push((all.text.len(), step.at));
                all.text += &piece.text;
            }
        }
        all
    }
}

/// Lets the language model judge the text each guess added since a place, except for the first
/// few characters. Its opinion counts as much as the number next to them says.
fn judge(page: &mut Page<'_>, guesses: &mut [(Place, usize, f32, &mut Guess)], likely: &mut Vec<f32>) {
    if !page.is_read() {
        return;
    }
    let mut asked = Vec::new();
    for (i, (from, skip, _, guess)) in guesses.iter().enumerate() {
        let start = asked.len();
        let mut to = guess.place;
        while to != *from && to != START {
            let before = page.parent(to);
            asked.push((i, before, page.last(to)));
            to = before;
        }
        asked.truncate(asked.len().saturating_sub(*skip).max(start));
    }
    asked.retain(|&(_, place, _)| page.open(place));
    page.read();
    for (i, place, c) in asked {
        page.likely(place, &[c], likely);
        let (.., weight, guess) = &mut guesses[i];
        guess.meant += *weight * likely[0];
    }
}

/// Adds a guess, or joins it with one that can only continue in the same way. Returns whether it
/// was added or is now the better half.
fn merge(all: &mut Vec<Guess>, guess: Guess, limit: usize) -> bool {
    let same = |g: &&mut Guess| g.place == guess.place && g.last == guess.last && g.closed == guess.closed;
    if let Some(old) = all.iter_mut().find(same) {
        let (a, b) = (old.total(), guess.total());
        let total = a.max(b) + (-(a - b).abs()).exp().ln_1p();
        let better = b > a;
        if better {
            *old = guess;
        }
        old.heard = total - old.meant;
        return better;
    }
    let room = all.len() < limit;
    if room {
        all.push(guess);
    }
    room
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::names::Name;
    use kotovox_core::lm::{LanguageModel, State, Token};

    /// Hears one line of the script at every step: pieces with their probabilities. The rest of
    /// each step is silence.
    struct Script {
        pieces: Vec<Piece>,
        steps: Vec<Vec<(PieceId, f32)>>,
        habit: Vec<f32>,
    }

    impl Script {
        fn new(script: &[&[(&str, f32)]]) -> Self {
            let mut tokens: Vec<_> = script.iter().flat_map(|s| s.iter().map(|p| p.0)).collect();
            tokens.sort_unstable();
            tokens.dedup();
            tokens.insert(BLANK as usize, "<blk>");
            let id = |t: &str| tokens.iter().position(|x| *x == t).unwrap() as PieceId;
            let steps = script.iter().map(|s| s.iter().map(|p| (id(p.0), p.1)).collect()).collect();
            let habit = vec![(1.0 / tokens.len() as f32).ln(); tokens.len()];
            Self { pieces: tokens.iter().map(|t| Piece::parse(t)).collect(), steps, habit }
        }

        /// Every word heard clearly, with a pause after each.
        fn clear(words: &str) -> Self {
            let sure: Vec<[(&str, f32); 1]> = words.split(' ').map(|w| [(w, 0.995)]).collect();
            let mut script: Vec<&[(&str, f32)]> = Vec::new();
            for word in &sure {
                script.extend([word as &[_], &[]]);
            }
            Self::new(&script)
        }
    }

    impl Ear for Script {
        fn pieces(&self) -> &[Piece] {
            &self.pieces
        }
        fn steps(&self) -> usize {
            self.steps.len()
        }
        fn next(&mut self, at: usize, lasts: &[[PieceId; 2]]) -> Result<Vec<f32>, Error> {
            let mut row = vec![1e-9f32; self.pieces.len()];
            row[BLANK as usize] = 1.0 - self.steps[at].iter().map(|p| p.1).sum::<f32>();
            self.steps[at].iter().for_each(|&(piece, p)| row[piece as usize] = p);
            let row: Vec<f32> = row.iter().map(|p| p.ln()).collect();
            Ok(row.repeat(lasts.len()))
        }
        fn habit(&mut self, _: [PieceId; 2]) -> Result<&[f32], Error> {
            Ok(&self.habit)
        }
    }

    /// Has read a few sentences, and expects what followed the last two characters there.
    struct Reader {
        book: &'static str,
        states: Vec<String>,
        capacity: usize,
        extra: usize,
        starts: usize,
        used: usize,
    }

    fn reader(book: &'static str) -> Reader {
        Reader { book, states: Vec::new(), capacity: 900, extra: 0, starts: 0, used: 0 }
    }

    impl LanguageModel for Reader {
        fn features(&self, before: &str) -> Option<kotovox_core::context::Features> {
            let mut vector = [0.; kotovox_core::context::WIDTH];
            vector[before.trim_end().chars().last()? as usize % kotovox_core::context::WIDTH] = 1.0;
            kotovox_core::context::Features::normalized(vector)
        }

        fn token(&self, piece: &str) -> Option<Token> {
            piece.chars().next().map(u32::from)
        }
        fn vocab_size(&self) -> usize {
            1000
        }
        fn search_capacity(&self) -> usize {
            self.capacity
        }
        fn extend_search(&mut self) -> usize {
            self.capacity + self.extra
        }
        fn begin(&mut self, context: &str, reserve: usize) -> State {
            assert!(reserve <= self.capacity);
            self.starts += 1;
            self.used = 0;
            self.states = vec![context.into()];
            0
        }
        fn append(&mut self, state: State, token: Option<Token>) -> State {
            self.used += 1;
            assert!(self.used <= self.capacity + self.extra, "more places than there is room for");
            let mut text = self.states[state as usize].clone();
            text.push(token.and_then(char::from_u32).unwrap());
            self.states.push(text);
            (self.states.len() - 1) as State
        }
        fn evaluate(&mut self) {}
        fn log_probs(&mut self, state: State, tokens: &[Token], out: &mut Vec<f32>) {
            let text = &self.states[state as usize];
            let from = text.char_indices().rev().nth(1).map_or(0, |(i, _)| i);
            let known = |t: &Token| {
                let next = format!("{}{}", &text[from..], char::from_u32(*t).unwrap());
                if self.book.contains(&next) { 0.3f32.ln() } else { 0.0005f32.ln() }
            };
            out.clear();
            out.extend(tokens.iter().map(known));
        }
        fn clear(&mut self) {
            self.states.clear();
        }
    }

    #[test]
    fn compare_only_the_changed_characters_with_cached_states() {
        let mut lm = reader("八K赫兹");
        let mut page = Page::new("八K", Some(&mut lm));
        let mut write = |text: &str| text.chars().fold(START, |at, c| page.write(at, c));
        let literal = write("个字吧");
        let unit = write("赫兹吧");
        let long = write("赫兹了吗");
        assert_eq!(page.contrast(literal, unit), None);
        assert!(page.open(literal) && page.open(unit));
        assert_eq!(page.contrast(literal, unit), None);
        page.read();
        assert!(page.contrast(literal, unit).unwrap() > 10.);
        assert!(page.contrast(unit, literal).unwrap() < -10.);
        assert_eq!(page.contrast(unit, unit), Some(0.));
        assert_eq!(page.contrast(literal, long), None);
    }

    #[test]
    fn short_names_need_the_right_continuation_and_a_word_boundary() {
        let readings = Readings::from_pinyin(&[
            ('千', "qian"),
            ('问', "wen"),
            ('万', "wan"),
            ('天', "tian"),
            ('请', "qing"),
        ]);
        let forms = [("千问".into(), "Qwen".into())];
        let mut names = [Name { weight: 1., heard: vec!["千万".into()], ..Name::new("千问") }];
        let mut terms = crate::terms::Terms::prepare(&forms, &mut names, &readings);
        // Never teach the beam that the number is an exact pronunciation.
        assert!(names[0].heard.is_empty());
        let mut lm = reader("千万不要，千万别急，千问大模型，天问一号，今天问，明天问，昨天问。");
        for (heard, expected) in [
            ("使用千万大模型", "使用千问大模型"),
            ("天问大模型", "千问大模型"),
            ("qwen天问对吧", "qwen千问对吧"),
            ("x_qwen天问对吧", "x_qwen天问对吧"),
            ("千万不要，千万别急", "千万不要，千万别急"),
            ("qwen千万不要", "qwen千万不要"),
            ("天问一号", "天问一号"),
            ("一千万大模型", "一千万大模型"),
            ("80千万大模型", "80千万大模型"),
            ("明天问大模型", "明天问大模型"),
            ("今天问大模型", "今天问大模型"),
            ("昨天问大模型", "昨天问大模型"),
            ("请问大模型", "请问大模型"),
            ("千万，天问", "千万，天问"),
            ("💬千万大模型，千万不要。", "💬千问大模型，千万不要。"),
        ] {
            let mut text = heard.to_owned();
            terms.resolve(&mut text, "", &readings, &mut lm, None);
            assert_eq!(text, expected, "{heard}");
            assert!(text.char_indices().map(|(i, _)| i).eq(heard.char_indices().map(|(i, _)| i)));
        }
        let mut other = crate::terms::Terms::prepare(&forms, &mut [], &readings);
        for (prefix, original) in [("今", "天问大模型"), ("一", "千万大模型")] {
            let mut text = original.to_owned();
            terms.resolve(&mut text, prefix, &readings, &mut lm, None);
            assert_eq!(text, original);
        }
        let mut text = "qwen天问".to_owned();
        other.resolve(&mut text, "", &readings, &mut lm, None);
        assert_eq!(text, "qwen天问");
        lm.capacity = 2;
        let mut text = "千万大模型".to_owned();
        other.resolve(&mut text, "千问", &readings, &mut lm, None);
        assert_eq!(text, "千万大模型");
    }

    #[test]
    fn reversing_an_edit_stops_the_short_name_suggestion() {
        let readings = Readings::from_pinyin(&[('千', "qian"), ('问', "wen"), ('万', "wan")]);
        let forms = [("千问".into(), "Qwen".into())];
        let mut names = [Name { weight: 1., heard: vec!["千问".into()], ..Name::new("千万") }];
        let mut terms = crate::terms::Terms::prepare(&forms, &mut names, &readings);
        let mut text = "千万大模型".to_owned();
        terms.resolve(&mut text, "千问", &readings, &mut reader("千问大模型"), None);
        assert_eq!(text, "千万大模型");
    }

    #[test]
    fn the_same_sound_can_be_a_project_or_an_ordinary_word() {
        let mut rank = kotovox_core::context::Preference::default();
        let book = "打开high tide 海边high tide";
        let r = reader(book);
        rank.observe(&r.features("打开").unwrap(), true);
        rank.observe(&r.features("海边").unwrap(), false);
        let name = Name {
            weight: 3.0,
            heard: vec!["high tide".into()],
            ranks: vec![("high tide".into(), rank)],
            ..Name::new("HiTide")
        };
        let hear = |before| {
            write(Script::clear("▁high ▁tide"), Some(reader(book)), before, std::slice::from_ref(&name))
        };
        assert_eq!(hear("打开"), "HiTide");
        assert_eq!(hear("海边"), "high tide");
        let direct =
            |before| write(Script::clear("▁HiTide"), Some(reader(book)), before, std::slice::from_ref(&name));
        assert_eq!(direct("打开"), "HiTide");
        assert_eq!(direct("海边"), "high tide");
    }

    #[test]
    fn a_corrected_phrase_keeps_both_readings_and_leaves_other_words_alone() {
        let hear =
            |pieces: &str, name: &Name| write(Script::clear(pieces), None, "", std::slice::from_ref(name));
        let trail = Name { weight: 3., heard: vec!["river tail".into()], ..Name::new("River Trail") };
        assert_eq!(hear("▁river ▁tail", &trail), "River Trail");
        assert_eq!(hear("▁river ▁trail", &trail), "River Trail");
        assert_eq!(hear("▁river ▁train", &trail), "river train");
        let coding = Name { weight: 3., heard: vec!["web coding".into()], ..Name::new("vibe coding") };
        assert_eq!(hear("▁web ▁coding", &coding), "vibe coding");
        assert_eq!(hear("▁web ▁development", &coding), "web development");
    }

    #[test]
    fn a_short_suffix_must_not_be_predicted_and_then_written_again() {
        let name = Name { weight: 3.0, heard: vec!["clear tree".into()], ..Name::new("KlearTree") };
        assert!(name.partial(" Clear", |_| false));
        assert!(name.partial("tree", |before| before == "clear"));
        assert!(!name.partial("clear tree", |_| false));
        let hear = |pieces| write(Script::clear(pieces), None, "", std::slice::from_ref(&name));
        assert_eq!(hear("▁clear"), "clear");
        assert_eq!(hear("▁clear ▁tree"), "KlearTree");
        assert_eq!(hear("▁clear ▁tree ▁tree"), "KlearTree tree");
    }

    const READINGS: &[(char, &str)] = &[
        ('额', "e"),
        ('现', "xian"),
        ('线', "xian"),
        ('程', "cheng"),
        ('成', "cheng"),
        ('县', "xian"),
        ('城', "cheng"),
        ('那', "na"),
        ('里', "li"),
    ];

    fn write(mut ear: Script, reader: Option<Reader>, before: &str, names: &[Name]) -> String {
        let readings = Readings::from_pinyin(READINGS);
        let mut names = Names::new(names.iter().cloned(), &readings);
        let weights = if reader.is_some() { Weights::default() } else { Weights::unread() };
        let mut reader = reader;
        let mut page = Page::new(before, reader.as_mut().map(|r| r as &mut dyn LanguageModel));
        let about = Circumstances { readings: &readings, names: &mut names, weights: &weights };
        decode(&mut ear, &mut page, about).unwrap().text
    }

    #[test]
    fn one_edit_can_use_a_typed_or_spoken_prefix_without_taking_over_a_fresh_field() {
        use kotovox_core::context::Preference;
        use kotovox_core::dictation::Hints;
        use kotovox_core::memory::Misheard;

        let mut rank = Preference::default();
        rank.observe(&reader("").features("打开").unwrap(), true);
        let mut edit = Misheard {
            meant: "MistKit".into(),
            heard: vec!["mist".into()],
            ranks: vec![("mist".into(), rank)],
            ..Default::default()
        };
        let mut hints = Hints::default();
        let hear = |before, pieces, hints: &Hints, edit: &Misheard| {
            write(Script::clear(pieces), Some(reader("")), before, &[Name::correction(edit, hints)])
        };
        assert_eq!(hear("", "▁mist", &hints, &edit), "mist");
        assert_eq!(hear("看见", "▁mist", &hints, &edit), "mist");
        assert_eq!(hear("打开", "▁mist", &hints, &edit), "MistKit");
        assert_eq!(hear("", "▁打 ▁开 ▁mist", &hints, &edit), "打开MistKit");
        hints.topic.push("MistKit".into());
        assert_eq!(hear("", "▁mist", &hints, &edit), "MistKit");
        hints.strengths.push(7);
        assert_eq!(hear("", "▁mist", &hints, &edit), "mist");
        edit.reinforced.push("mist".into());
        assert_eq!(hear("", "▁mist", &hints, &edit), "MistKit");
    }

    #[test]
    fn a_confirmed_homophone_need_not_take_over_an_unrelated_spelling() {
        let mut name =
            Name { weight: 1., heard: vec!["现成".into()], confirmed_only: true, ..Name::new("线程") };
        let hear =
            |pieces: &str, name: &Name| write(Script::clear(pieces), None, "", std::slice::from_ref(name));
        assert_eq!(hear("▁现 ▁成", &name), "线程");
        assert_eq!(hear("▁线 ▁程", &name), "线程");
        assert_eq!(hear("▁县 ▁城", &name), "县城");
        name.confirmed_only = false;
        assert_eq!(hear("▁县 ▁城", &name), "线程");
    }

    #[test]
    fn a_release_between_frames_cannot_return_a_half_heard_sentence() {
        use std::cell::Cell;
        let mut ear = Script::clear("▁我 ▁想 ▁试 ▁试");
        let readings = Readings::from_pinyin(READINGS);
        let mut names = Names::default();
        let weights = Weights { verbatim: true, ..Weights::unread() };
        let at = Cell::new(0);
        let stop = || {
            at.set(at.get() + 1);
            at.get() == 4
        };
        let about = Circumstances { readings: &readings, names: &mut names, weights: &weights };
        assert!(decode_until(&mut ear, &mut Page::new("", None), about, &stop).unwrap().is_none());
        assert_eq!(at.get(), 4);
        let about = Circumstances { readings: &readings, names: &mut names, weights: &weights };
        let heard = decode(&mut ear, &mut Page::new("", None), about).unwrap();
        assert_eq!(heard.text, "我想试试");
    }

    #[test]
    fn verbatim_keeps_hesitation_and_repeated_words() {
        let mut ear = Script::clear("▁嗯 ▁我 ▁想 ▁呃 ▁我 ▁想 ▁试 ▁试");
        let readings = Readings::from_pinyin(READINGS);
        let mut names = Names::new([], &readings);
        let weights = Weights { verbatim: true, ..Weights::unread() };
        let mut page = Page::new("", None);
        let about = Circumstances { readings: &readings, names: &mut names, weights: &weights };
        assert_eq!(decode(&mut ear, &mut page, about).unwrap().text, "嗯我想呃我想试试");
    }

    #[test]
    fn words_that_sound_alike_are_told_apart_by_reading() {
        let ear = || Script::new(&[&[("▁现", 0.7), ("▁线", 0.25)], &[], &[("▁成", 0.7), ("▁程", 0.25)]]);
        assert_eq!(write(ear(), None, "", &[]), "现成");
        assert_eq!(write(ear(), Some(reader("线程的问题")), "", &[]), "线程");
        // The text before the cursor counts as well.
        assert_eq!(write(ear(), Some(reader("一个线程 有现成")), "有", &[]), "现成");
        assert_eq!(write(ear(), Some(reader("一个线程 有现成")), "一个", &[]), "线程");
    }

    #[test]
    fn hesitations_are_left_out_with_their_commas() {
        let book = "我觉得还可以再快一点";
        let ear = Script::clear("▁我 ▁觉 ▁得 ， ▁呃 ， ▁还 ▁可 ▁以");
        assert_eq!(write(ear, Some(reader(book)), "", &[]), "我觉得还可以");
        let ear = Script::clear("▁额 ▁我 ▁觉 ▁得 ▁额 ▁还 ▁可 ▁以");
        assert_eq!(write(ear, Some(reader(book)), "", &[]), "我觉得还可以");
        // The same character stays where it belongs.
        let ear = Script::clear("▁余 ▁额 ▁不 ▁足");
        assert_eq!(write(ear, Some(reader("余额不足")), "", &[]), "余额不足");
        assert_eq!(write(Script::clear("▁嗯"), Some(reader(book)), "", &[]), "嗯");
    }

    #[test]
    fn hesitations_that_are_spelled_are_left_out_too() {
        let write = |words: &str| write(Script::clear(words), Some(reader("I think so. 我觉得")), "", &[]);
        assert_eq!(write("▁I ▁think , ▁u h , ▁so"), "I think so");
        assert_eq!(write("▁U h , ▁I ▁think ▁so"), "I think so");
        assert_eq!(write("▁我 ▁ U h ▁觉 ▁得"), "我觉得");
        // A part of a longer word is none.
        assert_eq!(write("▁I ▁u h u ru"), "I uhuru");
        assert_eq!(write("▁bl u h"), "bluh");
        // Unless there is nothing else.
        assert_eq!(write("▁U h ▁u h"), "Uh uh");
    }

    #[test]
    fn false_starts_are_said_once_and_real_repetitions_stay() {
        let book = "我想把字体调大。看看有没有。我们研究研究再说";
        let write = |words: &str| write(Script::clear(words), Some(reader(book)), "", &[]);
        assert_eq!(write("▁我 ▁想 ， ▁我 ▁想 ▁把 ▁字 ▁体"), "我想把字体");
        assert_eq!(write("▁我 ▁想 ▁我 ▁想 ▁我 ▁想 ▁把"), "我想把");
        assert_eq!(write("▁看 ▁看 ▁有 ▁没 ▁有"), "看看有没有");
        assert_eq!(write("▁我 ▁们 ▁研 ▁究 ▁研 ▁究 ▁再 ▁说"), "我们研究研究再说");
    }

    #[test]
    fn pronunciation_can_break_a_close_tie_without_overruling_clear_speech() {
        use crate::pronunciation::{Personal, SIZE, Template};
        use crate::transducer::Sounds;
        let run = |with_profile: bool, matches: bool, weight: f32| {
            let word = Name { heard: vec!["tide".into()], weight, ..Name::new("TideX") };
            let rd = Readings::default();
            let mut names = Names::new([word], &rd);
            if with_profile {
                let mut p = Personal::new(names.list(), |_, _| Template::from_parts(9, vec![23; SIZE], 1));
                let mut data = vec![0.; 18 * 512];
                data[..9 * 512].fill(if matches { 1.0 } else { -1.0 });
                p.listen(&Sounds::new(data, 512));
                names.personal = Some(Box::new(p));
            }
            let mut rows: Vec<&[(&str, f32)]> = vec![&[]; 18];
            rows[0] = &[("▁tide", 0.999)];
            rows[9] = &[("。", 0.999)];
            let mut ear = Script::new(&rows);
            let mut page = Page::new("", None);
            let about = Circumstances { readings: &rd, names: &mut names, weights: &Weights::unread() };
            decode(&mut ear, &mut page, about).unwrap().text
        };
        assert_eq!(run(false, true, 1.0), "tide。");
        assert_eq!(run(true, false, 1.0), "tide。");
        assert_eq!(run(true, true, 1.0), "TideX。");
        assert_eq!(run(true, true, 0.1), "tide。");
    }

    #[test]
    fn names_are_written_in_their_own_spelling() {
        let names = [Name::new("kotovox"), Name::new("niri")];
        let book = "打开项目。那里的配置。打开nearest";
        let write = |words: &str| write(Script::clear(words), Some(reader(book)), "", &names);
        assert_eq!(write("▁打 ▁开 ▁co to vo x ▁项 ▁目"), "打开kotovox项目");
        assert_eq!(write("▁打 ▁开 ▁code ▁box ▁项 ▁目"), "打开kotovox项目");
        assert_eq!(write("▁那 ▁里 ▁的 ▁配 ▁置"), "那里的配置");
        // A part of a longer word is not a name.
        assert_eq!(write("▁打 ▁开 ▁near est"), "打开nearest");
    }

    #[test]
    fn a_word_that_was_corrected_wins_among_equals() {
        let ear = || Script::clear("▁现 ▁成");
        let word = Name { heard: vec!["现成".into()], ..Name::new("线程") };
        let book = "有个线程。有现成";
        assert_eq!(write(ear(), Some(reader(book)), "有个", &[]), "现成");
        assert_eq!(write(ear(), Some(reader(book)), "有个", std::slice::from_ref(&word)), "线程");
        assert_eq!(write(ear(), Some(reader(book)), "有", &[word]), "现成");
    }

    #[test]
    fn unclear_speech_is_not_dropped_because_it_reads_badly() {
        let unclear: Vec<[(&str, f32); 1]> =
            ["▁甲", "▁乙", "▁丙", "▁丁", "▁戊", "▁己"].iter().map(|w| [(*w, 0.65)]).collect();
        let script: Vec<&[(&str, f32)]> = unclear.iter().map(|w| w as &[_]).collect();
        let text = write(Script::new(&script), Some(reader("别的")), "", &[]);
        assert!(text.chars().count() >= 3, "{text}");
        // Nothing at all is the most likely at every moment, but not for all of them together.
        let split: &[(&str, f32)] = &[("▁甲", 0.3), ("▁乙", 0.25)];
        let text = write(Script::new(&[split, split, &[], &[]].repeat(6)), None, "", &[]);
        assert!(text.chars().count() >= 3, "{text}");
        // A single word is no exception.
        let word: &[(&str, f32)] = &[("▁甲", 0.7)];
        assert_eq!(write(Script::new(&[&[], word, &[]]), Some(reader("别的")), "", &[]), "甲");
    }

    #[test]
    fn a_weak_acoustic_loop_is_not_a_sentence() {
        let repeated = |s: &str| Heard {
            text: s.into(),
            pieces: s.char_indices().enumerate().map(|(i, (offset, _))| (offset, i)).collect(),
        };
        let mut alone = Alone::new();
        alone.pieces = 2;
        alone.strongest = 1.2;
        assert!(alone.weak_loop(&repeated("呀呀呀呀呀呀")));
        for kept in ["呀", "呀呀呀呀呀", "呀呀呀呀呀呀。", "呀呀好呀呀呀呀", "111111"] {
            assert!(!alone.weak_loop(&repeated(kept)));
        }
        alone.pieces = 3;
        assert!(!alone.weak_loop(&repeated("呀呀呀呀呀呀")));
        alone.pieces = 2;
        alone.strongest = 2.5;
        assert!(!alone.weak_loop(&repeated("呀呀呀呀呀呀")));
        assert_eq!(write(Script::clear("▁试 ▁试 ▁试 ▁试 ▁试 ▁试"), None, "", &[]), "试试试试试试");
    }

    #[test]
    fn noise_is_not_filled_with_words() {
        let noise: &[(&str, f32)] = &[("▁甲", 0.05), ("▁乙", 0.05), ("▁嗯", 0.05)];
        for count in [0, 1, 20, 500] {
            assert_eq!(write(Script::new(&vec![noise; count]), Some(reader("别的")), "", &[]), "");
            assert_eq!(write(Script::new(&vec![noise; count]), None, "", &[]), "");
        }
    }

    #[test]
    fn only_roll_a_preview_after_trying_the_extra_space() {
        let mut model = Reader { capacity: 32, extra: 16, ..reader("") };
        {
            let mut page = Page::new("", Some(&mut model));
            let mut at = START;
            for _ in 0..50 {
                page.make_room(1, &[at]);
                at = page.write(at, '甲');
                assert!(page.open(at));
                page.read();
            }
            assert_eq!(page.between(START, at), "甲".repeat(50));
        }
        assert_eq!(model.starts, 2);
        assert_eq!(model.states[0], "甲".repeat(24));
        assert_eq!(model.used, 26);
    }

    #[test]
    fn long_speech_does_not_run_out_of_room() {
        let words = "▁打 ▁开 ▁co to vo x ▁项 ▁目 ， ".repeat(30);
        let long = Reader { capacity: 300, ..reader("打开kotovox项目，打开") };
        let text = write(Script::clear(words.trim()), Some(long), "", &[Name::new("kotovox")]);
        assert_eq!(text.matches("打开kotovox项目").count(), 30, "{text}");
    }

    #[test]
    fn latin_words_are_spaced_but_chinese_is_not() {
        let ear = || Script::clear("▁run ▁the ▁test s . ▁然 ▁后 ▁push ▁it");
        assert_eq!(write(ear(), None, "", &[]), "run the tests.然后push it");
        assert_eq!(write(Script::clear("▁run"), None, "please", &[]), " run");
        // Capital letters can follow the start of a word on their own.
        assert_eq!(write(Script::clear("▁ H on g ▁在 ▁ K on g ▁by ▁ T"), None, "", &[]), "Hong在Kong by T");
        assert_eq!(write(Script::clear("▁ H on g ▁在"), Some(reader("在Hong")), "在", &[]), "Hong在");
    }
}
