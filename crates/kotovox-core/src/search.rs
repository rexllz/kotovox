// SPDX-License-Identifier: GPL-3.0-only
//
// Portions of this beam search and log-space score combination are ported and modified (2026)
// from Fcitx5 Nuiro by tsubaki39 (https://github.com/tsubaki39/fcitx5-nuiro, GPL-3.0-only),
// extended in Kotovox to search over input byte positions with Latin words and prefix caching.

//! Beam search over positions in the input.
//!
//! All hypotheses at one position have used the same keys, so a Chinese character and a ten-letter
//! English word compete fairly. The model runs once per position for all survivors, and the
//! letters of possible Latin words are scored in that same run.

use crate::lattice::{Label, Lattice};
use crate::lm::{LanguageModel, State};

/// Share of each route in the geometric part of [`combine`].
const PRIOR_WEIGHT: f32 = 1.0 / 6.0;
/// Hypotheses this far behind the best at their position are dropped.
const MARGIN: f32 = 5.0;
/// Hypotheses per position that Latin words may follow.
const LATIN_WIDTH: usize = 2;
const LATIN_WORDS: usize = 6;

/// Joins what the model and the dictionary say about the same text. Either can carry a word the
/// other finds unlikely, but both keep some influence.
fn combine(neural: f32, prior: f32) -> f32 {
    if neural == f32::NEG_INFINITY || prior == f32::NEG_INFINITY {
        // No prior forbids the step. An unknown token leaves the decision to the prior.
        return prior;
    }
    let sum = neural.max(prior) + (-(neural - prior).abs()).exp().ln_1p();
    (1.0 - 2.0 * PRIOR_WEIGHT) * sum + PRIOR_WEIGHT * (neural + prior)
}

/// One step of a sentence: a character or a whole Latin word.
#[derive(Clone, Copy)]
struct Frame {
    end: usize,
    /// Best score of the text so far.
    score: f32,
    /// Model score alone, and how many pieces it does not know.
    neural: f32,
    unknown: u32,
    spelling: f32,
    piece: Piece,
}

#[derive(Clone, Copy, PartialEq)]
enum Piece {
    Start,
    Char(char),
    Latin { start: usize, index: usize },
}

struct Hypothesis {
    trace: Vec<Frame>,
    /// Words begun but not finished: term id and the trace length before it.
    open: Vec<(u32, u32)>,
    state: State,
    rank: f32,
}

struct Extension {
    parent: usize,
    edge: usize,
    label: Label,
    frame: Frame,
    rank: f32,
}

pub struct Sentence {
    pub text: String,
    /// Where each character or Latin word ends in the input.
    pub splits: Vec<usize>,
}

pub struct Settings<'a> {
    pub width: usize,
    pub results: usize,
    /// Extra finished paths to keep for the next page, without widening the search.
    pub more: usize,
    pub cancelled: &'a dyn Fn() -> bool,
}

/// A single completed search. Reconstruct the winning paths with fresh model
/// handles, without rescoring discarded alternatives in the shared prefix.
#[derive(Default)]
pub struct Cache {
    pub previous: Option<Lattice>,
    width: usize,
    letter_limit: Option<usize>,
    steps: Vec<Step>,
}

struct Step {
    letters_spent: usize,
    chosen: Vec<Extension>,
}

/// Returns complete sentences, best first. `None` means the search was cancelled.
pub fn run(
    lattice: &mut Lattice,
    model: &mut dyn LanguageModel,
    context: &str,
    settings: &Settings<'_>,
    cache: &mut Cache,
) -> Option<Vec<Sentence>> {
    let end = lattice.edges.len();
    if end == 0 {
        return Some(Vec::new());
    }
    let stops = {
        let mut stop = vec![false; end + 1];
        stop[0] = true;
        for i in 0..end {
            lattice.edges[i].iter().for_each(|e| stop[e.end] = true);
            lattice.latin[i].iter().for_each(|w| stop[w.end] = true);
        }
        stop.iter().filter(|&&s| s).count()
    };
    let letters: usize = lattice
        .latin
        .iter()
        .map(|list| list.iter().take(LATIN_WORDS).map(|w| w.tokens.len()).sum::<usize>())
        .sum::<usize>()
        * LATIN_WIDTH;
    let capacity = model.search_capacity();
    // With an uncapped budget every speculative word fits. Otherwise the
    // cap must match before we can replay the same decisions.
    let letter_limit = (letters > capacity / 2).then_some(capacity / 2);
    let letters = letters.min(capacity / 2);
    let width = settings.width.min((capacity - letters) / stops).max(1);
    let reuse =
        if cache.width == width && cache.letter_limit == letter_limit && model.can_reuse_scores(context) {
            lattice.replay
        } else {
            0
        };
    cache.steps.truncate(reuse);
    cache.width = width;
    cache.letter_limit = letter_limit;
    let mut letters_left = letters - cache.steps.last().map_or(0, |step| step.letters_spent);
    let root = model.begin(context, (letters + width * stops).min(capacity));
    let vocabulary = (model.vocab_size() as f32).ln();
    let mut scores = Vec::new();
    if !context.is_empty() {
        // The first character decides how well a word follows the context.
        for prefix in lattice.words.iter_mut().chain(&mut lattice.singles) {
            if let Some(token) = prefix.first {
                model.log_probs(root, &[token], &mut scores);
                prefix.score += 0.3 * (scores[0] + vocabulary).clamp(-4.0, 4.0);
            }
        }
    }

    let lattice = &*lattice;
    let character_total = lattice.character_total;
    let total = lattice.total;
    let mut waiting: Vec<Vec<Extension>> = (0..=end).map(|_| Vec::new()).collect();
    // Parents of waiting extensions. Kept for the whole search because edges skip positions.
    let mut all: Vec<Hypothesis> = Vec::new();
    let start = Frame { end: 0, score: 0.0, neural: 0.0, unknown: 0, spelling: 0.0, piece: Piece::Start };
    all.push(Hypothesis { trace: vec![start], open: Vec::new(), state: root, rank: 0.0 });
    let mut here = 0..1;
    let mut latin_scores: Vec<(usize, usize, f32, u32)> = Vec::new();
    for at in 0..end {
        if (settings.cancelled)() {
            return None;
        }
        if at > 0 {
            let first = all.len();
            if at > reuse {
                let chosen = select(std::mem::take(&mut waiting[at]), width, Stage::Prefix, &all);
                cache.steps.push(Step { letters_spent: letters - letters_left, chosen });
            }
            for e in &cache.steps[at - 1].chosen {
                let next = advance(e, &all[e.parent], lattice, model);
                all.push(next);
            }
            here = first..all.len();
        }
        if at < reuse || here.is_empty() || (lattice.edges[at].is_empty() && lattice.latin[at].is_empty()) {
            continue;
        }
        // Speculate on the letters of Latin words, then run the model once for everything.
        let mut chains = Vec::new();
        latin_scores.clear();
        for (index, word) in lattice.latin[at].iter().enumerate().take(LATIN_WORDS) {
            for h in here.clone().take(LATIN_WIDTH) {
                if word.tokens.len() > letters_left {
                    continue;
                }
                letters_left -= word.tokens.len();
                // An unknown token makes the dictionary solely responsible for this
                // word's score. Build the model path only if the word survives.
                if word.tokens.is_empty() {
                    continue;
                }
                if word.tokens.iter().any(Option::is_none) {
                    latin_scores.push((index, h, 0.0, 1));
                    continue;
                }
                let mut state = all[h].state;
                let mut states = vec![state];
                for &token in &word.tokens[..word.tokens.len() - 1] {
                    state = model.append(state, token);
                    states.push(state);
                }
                chains.push((index, h, states));
            }
        }
        model.evaluate();
        for (index, h, states) in chains {
            let mut sum = 0.0;
            for (&state, token) in states.iter().zip(&lattice.latin[at][index].tokens) {
                model.log_probs(state, &[token.expect("known Latin token")], &mut scores);
                sum += scores[0];
            }
            latin_scores.push((index, h, sum, 0));
        }

        for h in here.clone() {
            let parent = &all[h];
            let last = *parent.trace.last().unwrap();
            for (edge_index, edge) in lattice.edges[at].iter().enumerate() {
                model.log_probs(parent.state, &edge.tokens, &mut scores);
                let finished = edge.end == end;
                let isolated = at == 0 && finished && context.is_empty();
                let mass = if isolated { character_total } else { total };
                let pool = &mut waiting[edge.end];
                let base = pool.len();
                for (i, (glyph, &lm)) in edge.glyphs.iter().zip(&scores).enumerate() {
                    let known = glyph.token.is_some();
                    let lm = if known { lm } else { f32::NEG_INFINITY };
                    let score = last.score + combine(lm, glyph.log_count - mass) - glyph.penalty;
                    let frame = Frame {
                        end: edge.end,
                        score,
                        neural: last.neural + if known { lm } else { 0.0 },
                        unknown: last.unknown + u32::from(!known),
                        spelling: last.spelling + edge.cost,
                        piece: Piece::Char(glyph.char),
                    };
                    let begun = last.score + combine(lm, glyph.best_start);
                    let label = Label { end: edge.end as u32, glyph: i as u32 };
                    let rank = if finished { score } else { score.max(begun) };
                    pool.push(Extension { parent: h, edge: edge_index, label, frame, rank });
                }
                // A finished word replaces the separate scores of its characters.
                for &(term, begin) in &parent.open {
                    let step = parent.trace.len() - begin as usize;
                    let label = lattice.label(term, step);
                    if label.end as usize != edge.end {
                        continue;
                    }
                    let before = &parent.trace[begin as usize - 1];
                    let e = &mut pool[base + label.glyph as usize];
                    let lm = if e.frame.unknown == before.unknown {
                        e.frame.neural - before.neural
                    } else {
                        f32::NEG_INFINITY
                    };
                    let info = lattice.term(term);
                    let share = (step + 1) as f32 / info.length as f32;
                    let score = before.score + combine(lm, info.prior * share);
                    if step + 1 == info.length as usize {
                        e.frame.score = e.frame.score.max(score);
                        e.rank = e.rank.max(score);
                    } else if !finished {
                        e.rank = e.rank.max(score);
                    }
                }
                let spelling = last.spelling + edge.cost;
                pool[base..].iter_mut().for_each(|e| e.rank -= spelling);
                let mut i = base;
                while i < pool.len() {
                    if pool[i].rank.is_finite() {
                        i += 1
                    } else {
                        pool.swap_remove(i);
                    }
                }
            }
        }
        for &(index, h, neural, unknown) in &latin_scores {
            let word = &lattice.latin[at][index];
            let last = all[h].trace.last().unwrap();
            let lm = if unknown == 0 { neural } else { f32::NEG_INFINITY };
            let score = last.score + combine(lm, word.prior);
            let spelling = last.spelling + word.cost;
            let frame = Frame {
                end: word.end,
                score,
                neural: last.neural + neural,
                unknown: last.unknown + unknown,
                spelling,
                piece: Piece::Latin { start: at, index },
            };
            let label = Label { end: word.end as u32, glyph: u32::MAX };
            waiting[word.end].push(Extension { parent: h, edge: 0, label, frame, rank: score - spelling });
        }
    }
    if (settings.cancelled)() {
        return None;
    }
    let done = select(std::mem::take(&mut waiting[end]), settings.results, Stage::Final(settings.more), &all);
    let sentence = |e: Extension| {
        let (mut text, mut splits) = (String::new(), Vec::new());
        for frame in all[e.parent].trace.iter().chain([&e.frame]) {
            match frame.piece {
                Piece::Start => continue,
                Piece::Char(c) => text.push(c),
                Piece::Latin { start, index } => text.push_str(&lattice.latin[start][index].text),
            }
            splits.push(frame.end);
        }
        Sentence { text, splits }
    };
    Some(done.into_iter().map(sentence).collect())
}

fn advance(
    e: &Extension,
    parent: &Hypothesis,
    lattice: &Lattice,
    model: &mut dyn LanguageModel,
) -> Hypothesis {
    let mut trace = Vec::with_capacity(parent.trace.len() + 1);
    trace.extend_from_slice(&parent.trace);
    trace.push(e.frame);
    let mut open = Vec::new();
    let state = match e.frame.piece {
        Piece::Latin { start, index } => {
            lattice.latin[start][index].tokens.iter().fold(parent.state, |s, &t| model.append(s, t))
        }
        _ => {
            let start = parent.trace.last().unwrap().end;
            let glyph = &lattice.edges[start][e.edge].glyphs[e.label.glyph as usize];
            for &(term, begin) in &parent.open {
                let step = parent.trace.len() - begin as usize;
                if step + 1 < lattice.term(term).length as usize && lattice.label(term, step) == e.label {
                    open.push((term, begin));
                }
            }
            open.extend(lattice.starting_at(glyph).map(|t| (t, parent.trace.len() as u32)));
            model.append(parent.state, glyph.token)
        }
    };
    Hypothesis { trace, open, state, rank: e.rank }
}

enum Stage {
    Prefix,
    Final(usize),
}

/// Keeps the best extensions, one for each distinct text.
fn select(mut pool: Vec<Extension>, limit: usize, stage: Stage, all: &[Hypothesis]) -> Vec<Extension> {
    // Equal texts can come from different syllable boundaries, so look a little further.
    let look = limit.saturating_mul(3).min(pool.len());
    // Use exactly the same shortlist, including the order of any tied
    // scores. Only take more of the paths that survived the original cut.
    let (required, limit) = match stage {
        Stage::Prefix => (0, limit),
        Stage::Final(more) => (limit, limit.saturating_add(more)),
    };
    if look == 0 {
        return Vec::new();
    }
    let order = |a: &Extension, b: &Extension| {
        b.rank.total_cmp(&a.rank).then_with(|| all[b.parent].rank.total_cmp(&all[a.parent].rank))
    };
    if look < pool.len() {
        pool.select_nth_unstable_by(look - 1, order);
        pool.truncate(look);
    }
    pool.sort_by(order);
    let best = pool[0].rank;
    let mut kept: Vec<Extension> = Vec::with_capacity(limit.min(pool.len()));
    for e in pool {
        if kept.len() == limit || kept.len() >= required && best - e.rank > MARGIN {
            break;
        }
        let duplicate = kept.iter().any(|other| {
            other.frame.piece == e.frame.piece
                && all[other.parent]
                    .trace
                    .iter()
                    .map(|f| f.piece)
                    .eq(all[e.parent].trace.iter().map(|f| f.piece))
        });
        if !duplicate {
            kept.push(e);
        }
    }
    kept
}
