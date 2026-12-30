//! Reconsider a two-character name once the following word has actually
//! been heard. By then the rarer spelling may have left the acoustic beam.
use crate::names::Name;
use crate::page::{Page, START};
use kotovox_core::lexicon::Lexicon;
use kotovox_core::lm::LanguageModel;
use kotovox_core::sound::Readings;
use std::collections::HashMap;

// Both characters in these ranges occupy three UTF-8 bytes.
const WIDTH: usize = 6;
const LIMIT: usize = 32;

fn han(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

fn pair(text: &str) -> bool {
    text.len() == WIDTH && text.chars().all(han)
}

// One character is unchanged. In the other, allow at most one changed phone.
fn similar(a: &str, b: &str, readings: &Readings) -> bool {
    let mut differences = a.chars().zip(b.chars()).filter(|(x, y)| x != y);
    let Some((x, y)) = differences.next() else { return false };
    if differences.next().is_some() {
        return false;
    }
    let (Some(x), Some(y)) = (readings.get(x), readings.get(y)) else { return false };
    x.len() == y.len() && x.iter().zip(y).filter(|(a, b)| a != b).count() <= 1
}

fn number(c: char) -> bool {
    c.is_numeric() || "零一二三四五六七八九十百千万亿两几数".contains(c)
}

fn has_word(text: &str, latin: &str) -> bool {
    !latin.is_empty()
        && text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|w| w.eq_ignore_ascii_case(latin))
}

struct Term {
    word: String,
    latin: String,
    expected: bool,
    // A learned alias for a name absent from the dictionary is evidence for
    // that exact pair only. Do not generalize it to other spellings.
    aliases: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Terms {
    terms: Vec<Term>,
    // Never reapply a suggestion that the speaker explicitly reversed.
    rejected: Vec<(String, String)>,
    // Reuse comparisons between previews of this recording only.
    scores: HashMap<(String, String, Option<char>), Score>,
}

impl Terms {
    pub(crate) fn prepare(forms: &[(String, String)], names: &mut [Name], readings: &Readings) -> Self {
        let mut result = Self::default();
        for (word, latin) in forms {
            if pair(word) {
                let expected = names.iter().any(|n| n.weight > 0. && n.text == *word);
                result.terms.push(Term {
                    word: word.clone(),
                    latin: latin.clone(),
                    expected,
                    aliases: vec![],
                });
            }
        }
        for name in names.iter_mut().filter(|n| pair(&n.text) && !n.heard.is_empty()) {
            let mut aliases = Vec::new();
            name.heard.retain(|old| {
                if !pair(old) || !similar(old, &name.text, readings) {
                    return true;
                }
                result.rejected.push((name.text.clone(), old.clone()));
                if name.ranks.iter().any(|(s, r)| s == old && r.contested()) {
                    result.rejected.push((old.clone(), name.text.clone()));
                }
                // True homophones can still compete in the ordinary beam. A
                // different reading must wait for evidence from the next word.
                if readings.sounds(old) == readings.sounds(&name.text) {
                    return true;
                }
                aliases.push(old.clone());
                false
            });
            if !aliases.is_empty() && !result.terms.iter().any(|t| t.word == name.text) {
                result.terms.push(Term {
                    word: name.text.clone(),
                    latin: String::new(),
                    expected: true,
                    aliases,
                });
            }
        }
        result
    }

    pub(crate) fn resolve(
        &mut self,
        text: &mut String,
        before: &str,
        readings: &Readings,
        lm: &mut dyn LanguageModel,
        lexicon: Option<&Lexicon>,
    ) {
        if self.terms.is_empty() {
            return;
        }
        let mut changes = Vec::new();
        for (start, first) in text.char_indices() {
            if !han(first) {
                continue;
            }
            let Some(old) = text.get(start..start + WIDTH).filter(|s| pair(s)) else { continue };
            let left = if start == 0 { before } else { &text[..start] };
            let right = &text[start + WIDTH..];
            // Keep quantities and numbered names intact, even on a technical topic.
            if left.ends_with(number) || right.starts_with(number) {
                continue;
            }
            let bytes = right.chars().take(3).take_while(|&c| han(c)).count() * 3;
            let tail = &right[..bytes];
            let mut best = None;
            for term in &self.terms {
                if !similar(old, &term.word, readings)
                    || !term.aliases.is_empty() && !term.aliases.iter().any(|s| s == old)
                    || self.rejected.iter().any(|(from, to)| from == old && to == &term.word)
                {
                    continue;
                }
                let attested = term.expected || before.contains(&term.word) || text.contains(&term.word);
                let active = attested || has_word(before, &term.latin) || has_word(text, &term.latin);
                // A Latin label next to an independently attested Chinese spelling
                // can identify the name without a long continuation.
                let label = attested
                    && !term.latin.is_empty()
                    && left
                        .trim_end()
                        .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(&term.latin));
                if tail.len() < WIDTH && !label {
                    continue;
                }
                // Check the preceding syllable if changing the first character
                // might split a word that began earlier.
                let prefix = left.chars().next_back().filter(|c| han(*c) && !term.word.starts_with(first));
                let key = (old.to_owned(), format!("{}{tail}", term.word), prefix);
                let score = if let Some(&score) = self.scores.get(&key) {
                    score
                } else {
                    if self.scores.len() >= LIMIT {
                        continue;
                    }
                    let Some(score) = assess(lm, old, term, tail, prefix, readings, lexicon) else {
                        continue;
                    };
                    self.scores.insert(key, score);
                    score
                };
                if score.fits(active, label) && best.is_none_or(|(b, _, _)| score.phrase > b) {
                    best = Some((score.phrase, &term.word, score.head));
                }
            }
            if let Some((_, word, head)) = best {
                changes.push((start, word, head));
            }
        }
        // Equal byte widths keep every acoustic timestamp valid.
        let mut end = 0;
        for (start, word, head) in changes {
            if start >= end {
                end = start + WIDTH;
                text.replace_range(start..end, word);
                if let Some(c) = head {
                    text.replace_range(end..end + 3, c.encode_utf8(&mut [0; 4]));
                    end += 3;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Score {
    phrase: f32,
    continuation: f32,
    boundary: f32,
    new_tail: f32,
    head: Option<char>,
}

impl Score {
    // Gains are in natural logs. Without a cue, only rescue a less frequent
    // name if the continuation strongly reverses the initial preference.
    fn fits(self, active: bool, label: bool) -> bool {
        self.boundary > -3.
            && (label && self.continuation > -3.
                || active && self.phrase > 0. && self.continuation > 1.5
                || self.phrase > 3. && self.continuation > 6. && self.phrase < self.continuation)
    }
}

// A frequent wrong spelling can pull the first syllable of the next
// word with it. Only try a unique dictionary homophone. Check the gain
// from the name alone, the next word alone and both changes together.
fn assess(
    lm: &mut dyn LanguageModel,
    old: &str,
    term: &Term,
    tail: &str,
    prefix: Option<char>,
    readings: &Readings,
    lexicon: Option<&Lexicon>,
) -> Option<Score> {
    let score = compare(lm, old, &term.word, tail, prefix)?;
    if score.phrase < 0.
        && prefix.is_none()
        && !term.latin.is_empty()
        && let Some(head) = lexicon.and_then(|l| l.homophone_head(tail))
        && han(head)
        && let Some(original) = tail.chars().next()
        && readings.get(original).is_some()
        && readings.get(original) == readings.get(head)
    {
        let next = format!("{head}{}", &tail[3..]);
        if let Some(mut alternate) = compare(lm, old, &term.word, &next, prefix)
            && alternate.fits(false, false)
            && alternate.new_tail - score.new_tail > 6.
            && score.phrase + alternate.new_tail - score.new_tail > 3.
        {
            alternate.head = Some(head);
            return Some(alternate);
        }
    }
    Some(score)
}

// Score two spellings with identical right context in one batch. No
// generation, no extra model. Never score an unknown character as evidence.
fn compare(
    lm: &mut dyn LanguageModel,
    old: &str,
    new: &str,
    tail: &str,
    prefix: Option<char>,
) -> Option<Score> {
    if lm.search_capacity() < 2 * (2 + tail.chars().count()) + 1
        || old
            .chars()
            .chain(new.chars())
            .chain(tail.chars())
            .chain(prefix)
            .any(|c| lm.token(c.encode_utf8(&mut [0; 4])).is_none())
    {
        return None;
    }
    let mut page = Page::new("", Some(lm));
    let mut probes = Vec::new();
    for (word, sign) in [(old, -1.), (new, 1.)] {
        let mut at = START;
        for (i, c) in word.chars().chain(tail.chars()).enumerate() {
            probes.push((sign, i, at, c));
            if !page.open(at) {
                return None;
            }
            at = page.write(at, c);
        }
    }
    let boundary = if let Some(c) = prefix {
        let place = page.write(START, c);
        if !page.open(place) {
            return None;
        }
        Some(place)
    } else {
        None
    };
    page.read();
    let mut result = Score::default();
    let mut score = Vec::new();
    for (sign, i, at, c) in probes {
        page.likely(at, &[c], &mut score);
        result.phrase += sign * score[0];
        if i >= 2 {
            result.continuation += sign * score[0];
            if sign > 0. {
                result.new_tail += score[0];
            }
        }
        if i == 0
            && let Some(place) = boundary
        {
            page.likely(place, &[c], &mut score);
            result.boundary += sign * score[0];
        }
    }
    Some(result)
}
