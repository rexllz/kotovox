//! Names that the speaker is likely to say, found by how they sound.

use kotovox_core::context::{Features, Preference, READING_TIE};
use kotovox_core::dictation::Hints;
use kotovox_core::lm::LanguageModel;
use kotovox_core::memory::Misheard;
use kotovox_core::sound::{self, Readings};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

/// Shorter names sound like too many other things.
const SHORTEST: usize = 3;
/// The same for initials that are said as a word, like "GUI".
const SHORTEST_INITIALS: usize = 5;
/// How much of a name may be misheard. A quarter is already the difference between "Noctalia" and
/// "actually".
const MISHEARD: f32 = 0.24;
/// Require clear negative evidence before restoring an explicitly corrected alias.
pub const RESTORE_MARGIN: f32 = -0.45;
/// Weak preferences need another cue before they can reverse an exact spelling.
const TIE: f32 = 0.15;
/// Extra weight for a personal name, in natural logs.
pub const OWN: f32 = 3.0;
/// A corrected Han spelling still has to read well.
const CHINESE: f32 = 1.0;
/// A single edit aims for a unit margin in its original context.
const RELATED: f32 = 0.5;
/// A familiar word ending can occur in a very different sentence.
const SIMILAR: f32 = 0.70;
/// The most names that one sound may stand for.
const MATCHES: usize = 3;
/// Remembered comparisons. Every preview of a recording asks for the same ones again.
const REMEMBERED: usize = 4096;
/// A name that a language model finds this surprising, in natural logs, is new to it.
const NEW: f32 = -18.0;
/// Text that any word could follow.
const NEUTRAL: &str = "用";

/// How well known a word must be to need no help with its sound, see [`Name::known`].
const ORDINARY: f32 = 3.0;

/// Whether the speaker meant the literal words, and a bounded log-score
/// multiplier. Compare two confirmed readings symmetrically. With a tied
/// reading or an older profile, keep the lexical preference from the edit.
pub fn literal_choice(rank: &Preference, cue: &Features) -> (bool, f32) {
    if rank.contested()
        && let Some(delta) = rank.contrast(cue)
        && delta.abs() > READING_TIE
    {
        return (delta < 0., (3. * delta).clamp(-1., 1.));
    }
    let margin = rank.score(cue).clamp(-1., 1.);
    (rank.contested() && margin < RESTORE_MARGIN, margin)
}

/// A word in its proper spelling: a Latin name, or a Chinese word the user prefers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Name {
    /// The spelling to write.
    pub text: String,
    /// How strongly it is expected, in natural logs. 0 is a name that merely exists.
    pub weight: f32,
    /// How well known it is in general, in natural logs. 0 is a word the models have hardly ever
    /// seen, so they are bound to mishear it. Ordinary words are heard well. They are only
    /// written in this spelling when they sound exactly like it.
    pub known: f32,
    /// Other things it has been heard as.
    pub heard: Vec<String>,
    /// Limit a correction to its own spelling and the user's confirmed
    /// mishearings when the current field supplies no further evidence.
    pub confirmed_only: bool,
    /// Check the prefix or the particular reading before using this name.
    pub needs_context: bool,
    /// Every word of the corrected phrase is in the technical dictionary.
    pub technical_phrase: bool,
    /// Specific aliases with enough confirmations to stand on their own.
    pub reinforced: Vec<String>,
    /// Learned preferences for particular mishearings. Unrelated matches stay unchanged.
    pub ranks: Vec<(String, kotovox_core::context::Preference)>,
}

// Automatic corrections this short need local evidence even after a repeat.
fn short_latin(text: &str) -> bool {
    text.len() <= 3 && text.is_ascii()
}

impl Name {
    /// A name that is only known by its spelling.
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    /// An automatic correction for one recording. Manually supplied names
    /// and the public vocabulary do not depend on the user's edit history.
    pub fn correction(word: &Misheard, hints: &Hints) -> Self {
        let text = &word.meant;
        let active = hints.is_active(text);
        let latin = text.is_ascii();
        let short = short_latin(text);
        // Two confirmed readings already have their own bidirectional decision.
        let contested = word.ranks.iter().any(|(_, rank)| rank.contested());
        let repeated = !short && !word.reinforced.is_empty();
        let multiple = word.heard.len() > 1;
        // After two confirmations an uncommon name can still turn up
        // with a slightly different sound. Do not extend that tolerance
        // to other aliases, short initials or a different phrase ending.
        // Repeating only a change in case teaches no new pronunciation.
        let familiar =
            repeated && !text.contains(' ') && word.reinforced.iter().any(|h| !h.eq_ignore_ascii_case(text));
        Self {
            text: text.clone(),
            weight: if !latin {
                CHINESE
            } else if !short || active {
                OWN
            } else {
                0.0
            },
            confirmed_only: !active && (!latin || multiple || contested || !familiar),
            needs_context: !active && (short || multiple || !(repeated || contested)),
            reinforced: if multiple && repeated { word.reinforced.clone() } else { Vec::new() },
            heard: word.heard.clone(),
            ranks: word.ranks.clone(),
            ..Self::default()
        }
    }

    fn supported<'a>(&self, text: &str, prefix: &impl Fn() -> Option<&'a Features>) -> bool {
        if !self.needs_context {
            return true;
        }
        let text = text.trim();
        let literal = self.heard.iter().any(|s| s.eq_ignore_ascii_case(text));
        if literal && self.reinforced.iter().any(|s| s.eq_ignore_ascii_case(text)) {
            return true;
        }
        // A complete alias can identify a name or a technical phrase.
        // When two ordinary phrases compete inside a sentence, use the
        // prefix as well. Similar sounds alone cannot take this shortcut.
        if literal
            && self.text.is_ascii()
            && self.text.len() > 3
            && text.contains(' ')
            && (!self.text.contains(' ') || self.technical_phrase || prefix().is_none())
        {
            return true;
        }
        // If a specific alias was heard, another alias of the same name
        // cannot lend its context to the decision.
        self.ranks.iter().any(|(alias, rank)| {
            if literal && !alias.eq_ignore_ascii_case(text) {
                return false;
            }
            // A short spelling cannot be reversed on its own. Only its
            // actual alias gets a second decision in contextual().
            (rank.contested() && (literal || !short_latin(&self.text)))
                || prefix().is_some_and(|cue| {
                    rank.score(cue) >= RELATED
                        && rank.correction_similarity(cue).is_none_or(|similarity| similarity >= SIMILAR)
                })
        })
    }

    /// Whether it is known well enough to need no help with its sound.
    pub fn is_ordinary(&self) -> bool {
        self.known > ORDINARY
    }

    /// Whether the language model can judge it. It knows all Chinese words and well-known names,
    /// but no new ones.
    pub fn is_readable(&self) -> bool {
        !self.text.is_ascii() || self.is_ordinary()
    }

    /// When recognition supplies the name itself, require one unambiguous
    /// alternative that the user has deliberately restored before.
    pub(crate) fn reversible(&self) -> bool {
        self.text.is_ascii()
            && self.text.len() > 3
            && self.heard.len() == 1
            && self.ranks.iter().any(|(_, r)| r.contested())
    }

    /// Only an explicit reverse correction can prefer the original words. If
    /// the acoustic path is incomplete, abstain rather than invent the rest.
    pub(crate) fn contextual(
        &self,
        heard: &str,
        sounds: &[u8],
        readings: &Readings,
        cue: Option<&Features>,
        topics: &HashMap<String, f32>,
    ) -> Option<(&str, f32, f32)> {
        let key = plain(heard);
        let exact = self.ranks.iter().find(|(alias, _)| plain(alias) == key);
        // A disputed spelling cannot cancel a different confirmed alias
        // of this name just because that edit had no usable prefix.
        if exact.is_none() && self.heard.iter().any(|s| plain(s) == key) {
            return Some((&self.text, 0., 0.));
        }
        let mut undo = false;
        let candidates = exact.map_or(self.ranks.as_slice(), std::slice::from_ref);
        for (alias, rank) in candidates {
            let (mut restore, mut margin) = cue.map_or((false, 0.), |c| literal_choice(rank, c));
            if rank.contested() && exact.is_some() && margin.abs() < TIE {
                // Break a tie in a short follow-up. A clear reading of the
                // current sentence always wins over the previous topic.
                let strength = |s: &str| topics.get(&s.to_ascii_lowercase()).copied().unwrap_or_default();
                let evidence = strength(&self.text) - strength(alias);
                if evidence.abs() >= 0.75 {
                    restore = evidence < 0.;
                    margin = (evidence * 0.5).clamp(-1., 1.);
                } else if cue.is_none() || margin == 0. {
                    return None;
                }
            } else if rank.contested() && cue.is_none() {
                return None;
            }
            if restore {
                undo = true;
                let original = readings.sounds(alias);
                // Apply the same phonetic limit in both directions. A close
                // alternative still pays the normal acoustic distance price.
                let direct = self.reversible() && margin <= -TIE && key == plain(&self.text);
                if alias.is_ascii()
                    && (exact.is_some() || direct || margin < RESTORE_MARGIN)
                    && original.len() >= SHORTEST
                    && let Some(cost) = sound::distance(sounds, &original, MISHEARD * original.len() as f32)
                {
                    return Some((alias, -margin, cost / original.len() as f32));
                }
            } else if exact.is_some() {
                return Some((&self.text, margin, 0.0));
            }
        }
        (!undo).then_some((&self.text, 0.0, 0.0))
    }

    // The same name can arrive from an explicit word list and from a
    // correction. Keep the first spelling and its priority, but retain
    // each alias for both contextual and acoustic matching.
    fn include_aliases(&mut self, other: Self) {
        for alias in other.heard {
            if !self.heard.iter().any(|s| s.eq_ignore_ascii_case(&alias)) {
                self.heard.push(alias);
            }
        }
        for (alias, rank) in other.ranks {
            if !self.ranks.iter().any(|(s, _)| s.eq_ignore_ascii_case(&alias)) {
                self.ranks.push((alias, rank));
            }
        }
    }

    /// A prefix is not yet a complete alias. Replacing it now would write
    /// the final word twice when the next piece arrives. Similarly, do not
    /// leave a prefix on the page when replacing the last part of an alias.
    pub(crate) fn partial(&self, heard: &str, precedes: impl Fn(&str) -> bool) -> bool {
        let heard = heard.trim();
        // A complete Latin name cannot pay for dropping an adjacent
        // character in "写MyProject" or "MyProject的". An explicitly
        // confirmed mixed-language alias still takes precedence.
        if self.text.is_ascii() && !heard.is_ascii() {
            let inner = heard.trim_matches(|c: char| !c.is_ascii()).trim();
            if !inner.is_empty()
                && inner.len() < heard.len()
                && (self.text.eq_ignore_ascii_case(inner)
                    || self.heard.iter().any(|s| s.eq_ignore_ascii_case(inner)))
                && !self.heard.iter().any(|s| s.eq_ignore_ascii_case(heard))
            {
                return true;
            }
        }
        self.heard.iter().any(|alias| {
            alias.match_indices(' ').any(|(i, _)| {
                alias[..i].eq_ignore_ascii_case(heard)
                    || alias[i + 1..].eq_ignore_ascii_case(heard) && precedes(&alias[..i])
            })
        })
    }
}

/// A name that sounds like something in the recording.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    /// Index into [`Names::list`].
    pub name: usize,
    /// The share of its sounds that were heard differently, see [`kotovox_core::sound::distance`].
    /// A short name has to be heard more exactly than a long one.
    pub difference: f32,
    /// It has the same letters, and differs only in case or spaces.
    pub same: bool,
}

/// Letters without case and spaces.
fn plain(text: &str) -> String {
    text.chars().filter(|c| *c != ' ').flat_map(char::to_lowercase).collect()
}

struct Shortlist {
    same: Option<usize>,
    /// Only an alias restricted to a particular spelling needs this extra key.
    spelling: Option<String>,
    choices: Vec<Match>,
}

/// The names expected in one recording.
#[derive(Default)]
pub struct Names {
    pub(crate) terms: crate::terms::Terms,
    pub(crate) quantities: crate::quantities::Quantities,
    pub(crate) topics: HashMap<String, f32>,
    pub(crate) personal: Option<Box<crate::pronunciation::Personal>>,
    list: Vec<Name>,
    /// Ways to say each name.
    exact: HashMap<Vec<u8>, Vec<usize>>,
    /// Each name in plain letters. "GitHub" and "github" are read differently, but are the same.
    spelled: HashMap<String, usize>,
    /// The same for names that may be misheard.
    loose: Vec<(Vec<u8>, usize)>,
    asked: HashMap<Vec<u8>, Shortlist>,
}

impl Names {
    /// Prepares names for comparison. If a name comes twice, the first spelling counts, together
    /// with everything it was heard as.
    pub fn new(names: impl IntoIterator<Item = Name>, readings: &Readings) -> Self {
        let mut all = Self::default();
        let mut ids = HashMap::<String, usize>::new();
        let names: Vec<Name> = names.into_iter().collect();
        // Somebody who once corrected "Noctalia" to "actually" still talks about Noctalia.
        let mine: HashSet<String> = names.iter().filter(|n| n.weight > 0.0).map(|n| plain(&n.text)).collect();
        for name in names {
            let heard = name.heard.iter().filter(|h| !mine.contains(&plain(h)));
            let mut shapes: Vec<_> = heard.map(|h| readings.sounds(h)).collect();
            let id = match ids.entry(name.text.to_ascii_lowercase()) {
                Entry::Occupied(entry) => {
                    let id = *entry.get();
                    all.list[id].include_aliases(name);
                    id
                }
                Entry::Vacant(entry) => {
                    shapes.push(readings.sounds(&name.text));
                    // Initials may be said as letters or as a word.
                    if sound::is_initials(&name.text) {
                        let word = readings.sounds(&name.text.to_ascii_lowercase());
                        let mut letters = Vec::new();
                        sound::spelled(&name.text, &mut letters);
                        shapes.pop();
                        shapes.push(letters);
                        shapes.extend(Some(word).filter(|w| w.len() >= SHORTEST_INITIALS));
                    }
                    all.spelled.entry(plain(&name.text)).or_insert(all.list.len());
                    all.list.push(name);
                    *entry.insert(all.list.len() - 1)
                }
            };
            for shape in shapes.into_iter().filter(|s| s.len() >= SHORTEST) {
                let exact = all.exact.entry(shape.clone()).or_default();
                if !exact.contains(&id) {
                    exact.push(id);
                    if all.list[id].weight > 0.0 || !all.list[id].is_ordinary() {
                        all.loose.push((shape, id));
                    }
                }
            }
        }
        // Common words in a corrected phrase can make a different ending
        // look close enough to replace. After merging duplicate entries,
        // keep the exact sounds of the phrase and all its confirmed aliases.
        all.loose.retain(|&(_, id)| {
            let name = &all.list[id];
            if name.heard.is_empty() {
                // A spelling saved in another field can only match through
                // the spelling index. A distance calculation cannot help.
                return !name.confirmed_only;
            }
            !name.text.is_ascii() || !name.text.contains(' ')
        });
        all
    }

    /// All names.
    pub fn list(&self) -> &[Name] {
        &self.list
    }

    /// Keep field-only evidence out of permanent preferences. A measurement
    /// requires the complete value and unit in an acoustic hypothesis.
    pub fn expect_topics<'a>(
        &mut self,
        before: &'a str,
        topics: impl Iterator<Item = (&'a str, f32)> + Clone,
    ) {
        self.topics = topics.clone().map(|(word, weight)| (word.to_ascii_lowercase(), weight)).collect();
        self.quantities = crate::quantities::Quantities::new(before, topics);
    }

    /// Supply the current encoder window before decoding. Ignored unless this recording
    /// has explicitly enabled pronunciation learning.
    pub fn observe_encoder(&mut self, sounds: &crate::transducer::Sounds) {
        if let Some(p) = self.personal.as_mut() {
            p.listen(sounds);
        }
    }

    /// The names that `heard` could have been, best first. The text is how it was written.
    pub fn closest(&mut self, heard: &[u8], text: &str) -> &[Match] {
        let (_, found) = self.candidates(heard, text);
        &found[..MATCHES.min(found.len())]
    }

    /// The acoustic cache can be shared between hypotheses. The words just
    /// before the match belong to one hypothesis and must be checked afresh.
    pub(crate) fn in_context<'a>(
        &mut self,
        heard: &[u8],
        text: &str,
        prefix: impl Fn() -> Option<&'a Features>,
    ) -> Vec<Match> {
        let (names, found) = self.candidates(heard, text);
        found.iter().filter(|m| names[m.name].supported(text, &prefix)).take(MATCHES).copied().collect()
    }

    fn candidates(&mut self, heard: &[u8], text: &str) -> (&[Name], &[Match]) {
        // Homophones can share a sound but only one is an exact spelling.
        let same = self.spelled.get(&plain(text)).copied();
        let text = text.trim();
        if self.asked.get(heard).is_none_or(|saved| {
            saved.same != same || saved.spelling.as_ref().is_some_and(|s| !s.eq_ignore_ascii_case(text))
        }) {
            if self.asked.len() >= REMEMBERED {
                self.asked.clear();
            }
            let mut found: Vec<Match> =
                same.iter().map(|&name| Match { name, difference: 0.0, same: true }).collect();
            let exact = self.exact.get(heard).into_iter().flatten().filter(|&&name| Some(name) != same);
            found.extend(exact.map(|&name| Match { name, difference: 0.0, same: false }));
            for (shape, name) in &self.loose {
                let length = shape.len() as f32;
                let Some(distance) = sound::distance(heard, shape, MISHEARD * length) else { continue };
                let difference = distance / length;
                match found.iter_mut().find(|m| m.name == *name) {
                    Some(m) => m.difference = m.difference.min(difference),
                    None => found.push(Match { name: *name, difference, same: false }),
                }
            }
            // Reject unrelated homophones before they can crowd allowed
            // names out of the shortlist. Even a miss depends on the text.
            let mut spelling = None;
            found.retain(|m| {
                let name = &self.list[m.name];
                if m.same || !name.confirmed_only {
                    return true;
                }
                spelling.get_or_insert_with(|| text.to_owned());
                name.heard.iter().any(|alias| alias.eq_ignore_ascii_case(text))
            });
            let order = |m: &Match| (m.difference, -self.list[m.name].weight);
            found.sort_by(|a, b| order(a).partial_cmp(&order(b)).unwrap_or(std::cmp::Ordering::Equal));
            // Keep a fallback when the strongest names need context. No
            // match after the third unconditional choice can ever be used.
            if found.len() > MATCHES
                && let Some((last, _)) = found
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| !self.list[m.name].needs_context)
                    .nth(MATCHES - 1)
            {
                found.truncate(last + 1);
            }
            self.asked.insert(heard.to_vec(), Shortlist { same, spelling, choices: found });
        }
        (&self.list, &self.asked[heard].choices)
    }
}

/// Finds out how well known each word is, by asking a language model to spell it. Ordinary words
/// need no help: the models hear and spell them well. See [`Name::known`].
pub fn familiarity(words: &[&str], reader: &mut dyn LanguageModel) -> Vec<f32> {
    let capacity = reader.search_capacity();
    let mut out = Vec::with_capacity(words.len());
    let mut rest = words;
    while !rest.is_empty() {
        // As many words at once as fit: one large batch is much faster than many small ones.
        let mut used = 0;
        let fits = |word: &&&str| {
            used += word.len();
            used <= capacity
        };
        let (now, later) = rest.split_at(rest.iter().take_while(fits).count().max(1));
        rest = later;
        let root = reader.begin(NEUTRAL, capacity);
        let mut ways = Vec::with_capacity(now.len());
        for word in now {
            let mut state = root;
            let mut way = Vec::with_capacity(word.len());
            for c in word.chars().take(capacity) {
                let token = reader.token(c.encode_utf8(&mut [0; 4]));
                way.push((state, token));
                state = reader.append(state, token);
            }
            ways.push(way);
        }
        reader.evaluate();
        let mut score = Vec::new();
        for way in ways {
            let mut total = 0.0;
            for (state, token) in way {
                let Some(token) = token else {
                    total = NEW;
                    break;
                };
                reader.log_probs(state, &[token], &mut score);
                total += score[0];
            }
            out.push((total - NEW).max(0.0));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_list_keeps_both_corrected_and_uncontested_readings() {
        let r = Readings::default();
        let word = Name { weight: 2., ..Name::new("RainDart") };
        let cue = Features::normalized([1.; kotovox_core::context::WIDTH]).unwrap();
        let mut rank = Preference::default();
        rank.observe(&cue, false);
        let correction = Name {
            heard: vec!["rain dock".into(), "ray dart".into()],
            ranks: vec![("rain dock".into(), rank)],
            ..Name::new("raindart")
        };
        let names = Names::new([word, correction.clone(), correction], &r);
        let [n] = names.list() else { panic!("expected one name") };
        assert_eq!(n.heard, ["rain dock", "ray dart"]);
        assert_eq!((n.text.as_str(), n.weight, n.ranks.len()), ("RainDart", 2., 1));
        let choose = |s, c| n.contextual(s, &r.sounds(s), &r, c, &HashMap::new()).map(|v| v.0);
        assert_eq!(choose("rain dock", Some(&cue)), Some("rain dock"));
        assert_eq!(choose("ray dart", Some(&cue)), Some("RainDart"));
        assert_eq!(choose("ray dart", None), Some("RainDart"));
    }

    #[test]
    fn a_direct_reversal_can_outweigh_an_old_average_in_either_direction() {
        let axis = |i: usize| {
            let mut v = [0.; kotovox_core::context::WIDTH];
            v[i] = 1.;
            v
        };
        let cue = |i, j| Features::normalized(axis(i)).unwrap().with_meaning(axis(j));
        let (first, second) = (cue(0, 0), cue(1, 1));
        for (prefer, count) in [(false, 1), (true, 1), (false, 40), (true, 40)] {
            let mut rank = Preference::default();
            for _ in 0..count {
                rank.observe(&first, prefer);
            }
            rank.observe(&second, !prefer);
            let original = rank.clone();
            rank.observe(&first, !prefer);
            // An exact match for the old direction was explicitly withdrawn.
            assert_eq!(rank.contrast(&first), None);
            assert_eq!(literal_choice(&rank, &first).0, prefer);
            assert_eq!(literal_choice(&rank, &second).0, prefer);
            rank.observe(&first, prefer);
            assert_eq!(literal_choice(&rank, &first).0, !prefer);
            // One accidental lexical collision cannot veto an unambiguous reading.
            assert_eq!(literal_choice(&original, &cue(0, 1)).0, prefer);
        }
    }

    #[test]
    fn a_recent_topic_only_breaks_a_tie_on_a_complete_alias() {
        let r = Readings::default();
        let cue = |i: usize| {
            let mut v = [0.; kotovox_core::context::WIDTH];
            v[i] = 1.;
            Features::normalized(v).unwrap()
        };
        let (project, literal) = (cue(3), cue(7));
        let mut rank = Preference::default();
        rank.observe(&project, true);
        rank.observe(&literal, false);
        let mut n = Name::new("HiTide");
        n.ranks.push(("high tide".into(), rank));
        let choose = |heard, context, topic: &str, strength| {
            let topics = HashMap::from([(topic.to_owned(), strength)]);
            n.contextual(heard, &r.sounds(heard), &r, context, &topics).map(|v| v.0)
        };
        assert_eq!(choose("high tide", None, "hitide", 1.), Some("HiTide"));
        assert_eq!(choose("high tide", None, "high tide", 1.), Some("high tide"));
        assert_eq!(choose("high tide", None, "hitide", 0.5), None);
        assert_eq!(choose("high", None, "hitide", 1.5), None);
        assert_eq!(choose("high tide", Some(&literal), "hitide", 1.5), Some("high tide"));
        assert_eq!(choose("high tide", Some(&project), "high tide", 1.5), Some("HiTide"));
    }

    #[test]
    fn finds_names_by_sound() {
        let list = ["kotovox", "niri", "LumaForge", "API", "ls"].map(Name::new);
        let mut names = Names::new(list, &Readings::default());
        let mut find = |heard: &str| {
            let sounds = Readings::default().sounds(heard);
            names.closest(&sounds, heard).first().map(|m| m.name)
        };
        assert_eq!([find("Cotovox"), find("codebox"), find("neary")], [Some(0), Some(0), Some(1)]);
        assert_eq!([find("luma four"), find("a p i"), find("api")], [Some(2), Some(3), Some(3)]);
        assert_eq!([find("keyboard"), find("never"), find("")], [None; 3]);
    }

    #[test]
    fn a_phrase_needs_the_whole_confirmed_alias_in_a_fresh_field() {
        let edit = Misheard {
            meant: "purple crate".into(),
            heard: vec!["purple great".into()],
            ..Default::default()
        };
        let name = Name::correction(&edit, &Hints::default());
        assert!(name.supported(" Purple Great", &|| None));
        assert!(!name.supported("purple grate", &|| None));
        assert!(!name.supported("purple", &|| None));
        assert!(!name.supported("great", &|| None));
        let cue = Features::normalized([1.; kotovox_core::context::WIDTH]).unwrap();
        assert!(!name.supported("purple great", &|| Some(&cue)));
        let technical = Name { technical_phrase: true, ..name };
        assert!(technical.supported(" Purple Great", &|| Some(&cue)));
        assert!(!technical.supported("purple grate", &|| Some(&cue)));
        let active = Hints { nearby: vec![edit.meant.clone()], ..Hints::default() };
        assert!(Name::correction(&edit, &active).supported("purple great", &|| Some(&cue)));
    }

    #[test]
    fn evidence_for_an_alias_stays_with_that_alias() {
        let cue = Features::normalized([1.; kotovox_core::context::WIDTH]).unwrap();
        let mut rank = Preference::default();
        rank.observe(&cue, true);
        let edit = Misheard {
            meant: "KlearTree".into(),
            heard: vec!["clear tree".into(), "cleary".into(), "clever".into()],
            ranks: vec![("cleary".into(), rank)],
            ..Default::default()
        };
        let name = Name::correction(&edit, &Hints::default());
        assert!(name.supported(" Clear Tree", &|| panic!("no prefix needed")));
        assert!(name.supported("CLEARY", &|| Some(&cue)));
        assert!(!name.supported("clever", &|| Some(&cue)));
        assert!(!name.supported("cleary", &|| None));
        assert!(!name.supported("clear", &|| None));
    }

    #[test]
    fn an_unambiguous_repeat_can_recover_a_nearby_sound_for_one_long_name() {
        let readings = Readings::default();
        let fresh = Hints::default();
        let mut edit = Misheard { meant: "Docker".into(), heard: vec!["dock".into()], ..Default::default() };
        let near = |w: &Misheard| {
            let name = Name::correction(w, &fresh);
            let mut names = Names::new([name], &readings);
            !names.in_context(&readings.sounds("dogger"), "dogger", || None).is_empty()
        };
        assert!(!near(&edit));
        edit.reinforced.push("dock".into());
        assert!(near(&edit));
        let style = Misheard {
            meant: "Docker".into(),
            heard: vec!["docker".into()],
            reinforced: vec!["docker".into()],
            ..Default::default()
        };
        assert!(!near(&style));
        let mut names = Names::new([Name::correction(&style, &fresh)], &readings);
        assert!(names.in_context(&readings.sounds("docker"), "docker", || None)[0].same);
        edit.heard.push("dark".into());
        assert!(!near(&edit));
        edit.heard.pop();
        for text in ["Dry Dock", "SDK", "程序"] {
            edit.meant = text.into();
            assert!(Name::correction(&edit, &fresh).confirmed_only);
        }
    }

    #[test]
    fn another_alias_cannot_borrow_a_repeat_or_a_reverse_correction() {
        let cue = Features::normalized([1.; kotovox_core::context::WIDTH]).unwrap();
        let mut preference = Preference::default();
        preference.observe(&cue, false);
        let edit = Misheard {
            meant: "MistKit".into(),
            heard: vec!["mist".into(), "knit".into(), "miss".into()],
            reinforced: vec!["mist".into()],
            ranks: vec![("knit".into(), preference)],
        };
        let name = Name::correction(&edit, &Hints::default());
        assert!(name.supported(" MIST", &|| None));
        assert!(name.supported("knit", &|| None));
        assert!(!name.supported("miss", &|| None));
        assert!(!name.supported("miss", &|| Some(&cue)));
        let active = Hints { topic: vec!["MistKit".into()], ..Hints::default() };
        assert!(Name::correction(&edit, &active).supported("miss", &|| None));
    }

    #[test]
    fn a_disputed_short_name_cannot_promote_itself_in_an_unrelated_field() {
        let axis = |i: usize| {
            let mut v = [0.; kotovox_core::context::WIDTH];
            v[i] = 1.;
            v
        };
        let cue = |a, b| Features::normalized(axis(a)).unwrap().with_meaning(axis(b));
        let (project, literal, other, conflict) = (cue(0, 0), cue(1, 1), cue(2, 2), cue(0, 1));
        let mut rank = Preference::default();
        rank.observe(&project, true);
        rank.observe(&literal, false);
        let edit = Misheard {
            meant: "Vex".into(),
            heard: vec!["veks".into()],
            ranks: vec![("veks".into(), rank)],
            ..Default::default()
        };
        let readings = Readings::default();
        let mut fresh = Names::new([Name::correction(&edit, &Hints::default())], &readings);
        let sound = readings.sounds("vex");
        for prefix in [None, Some(&literal), Some(&other), Some(&conflict)] {
            assert!(fresh.in_context(&sound, " vex", || prefix).is_empty());
        }
        assert!(fresh.in_context(&sound, "VEX", || Some(&project))[0].same);
        // The actual alias still goes through the two-way decision.
        let alias = readings.sounds("veks");
        for (prefix, expected) in [(&project, "Vex"), (&literal, "veks")] {
            let id = fresh.in_context(&alias, "veks", || Some(prefix))[0].name;
            let choice =
                fresh.list()[id].contextual("veks", &alias, &readings, Some(prefix), &HashMap::new());
            assert_eq!(choice.map(|v| v.0), Some(expected));
        }
        let active = Hints { topic: vec!["Vex".into()], ..Hints::default() };
        let mut here = Names::new([Name::correction(&edit, &active)], &readings);
        assert!(here.in_context(&sound, "vex", || None)[0].same);
    }

    #[test]
    fn a_whole_name_or_alias_cannot_swallow_a_neighboring_character() {
        let mut name = Name { heard: vec!["sun room".into()], ..Name::new("SunRune") };
        for span in ["写SunRune", " SUNRUNE的", "说sun room", "Sun Room里"] {
            assert!(name.partial(span, |_| false), "{span}");
        }
        for span in ["SunRune", "sun room", "森Rune", "写字"] {
            assert!(!name.partial(span, |_| false), "{span}");
        }
        name.heard.push("写SunRune".into());
        assert!(!name.partial("写SunRune", |_| false));
        assert!(name.partial("说SunRune", |_| false));
    }

    #[test]
    fn a_shared_word_ending_does_not_override_a_different_model_context() {
        let lexical = || Features::normalized([1.; kotovox_core::context::WIDTH]).unwrap();
        let meaning = |i| {
            let mut vector = [0.; kotovox_core::context::WIDTH];
            vector[i] = 1.;
            lexical().with_meaning(vector)
        };
        let (here, elsewhere) = (meaning(4), meaning(7));
        let mut rank = Preference::default();
        rank.observe(&here, true);
        assert!(rank.score(&elsewhere) >= RELATED);
        let edit = Misheard {
            meant: "KlearTree".into(),
            heard: vec!["cleary".into()],
            ranks: vec![("cleary".into(), rank)],
            ..Default::default()
        };
        let name = Name::correction(&edit, &Hints::default());
        assert!(name.supported("cleary", &|| Some(&here)));
        assert!(!name.supported("cleary", &|| Some(&elsewhere)));
        let missing = lexical();
        assert!(name.supported("cleary", &|| Some(&missing)));
        let active = Hints { topic: vec![edit.meant.clone()], ..Hints::default() };
        let name = Name::correction(&edit, &active);
        assert!(name.supported("cleary", &|| None));
    }

    #[test]
    fn one_recording_can_reuse_a_sound_with_different_prefixes() {
        let r = Readings::default();
        let mut here = [0.; kotovox_core::context::WIDTH];
        here[0] = 1.;
        let cue = Features::normalized(here).unwrap();
        here.swap(0, 1);
        let elsewhere = Features::normalized(here).unwrap();
        let mut preference = Preference::default();
        preference.observe(&cue, true);
        let names = ["Amber", "Birch", "Cedar", "Dawn"].into_iter().map(|word| Name {
            heard: vec!["mist".into()],
            ranks: vec![("mist".into(), preference.clone())],
            needs_context: word != "Dawn",
            ..Name::new(word)
        });
        let mut choices = Names::new(names, &r);
        let sounds = r.sounds("mist");
        let mut hits = |context| {
            choices.in_context(&sounds, "mist", || context).iter().map(|m| m.name).collect::<Vec<_>>()
        };
        assert_eq!(hits(None), [3]);
        assert_eq!(hits(Some(&cue)), [0, 1, 2]);
        assert_eq!(hits(Some(&elsewhere)), [3]);
        assert_eq!(hits(Some(&cue)), [0, 1, 2]);
    }

    #[test]
    fn other_homophones_cannot_fill_the_shortlist_or_reuse_a_confirmed_hit() {
        let readings = Readings::from_pinyin(&[
            ('线', "xian"),
            ('现', "xian"),
            ('闲', "xian"),
            ('县', "xian"),
            ('先', "xian"),
            ('程', "cheng"),
            ('成', "cheng"),
            ('乘', "cheng"),
            ('城', "cheng"),
        ]);
        let mut choices =
            ["线程", "现成", "闲乘"].map(|t| Name { weight: 1.0, confirmed_only: true, ..Name::new(t) });
        choices[0].heard.push("线成".into());
        let mut names = Names::new(choices.into_iter().chain([Name::new("县城")]), &readings);
        let mut matches =
            |text| names.closest(&readings.sounds(text), text).iter().map(|m| m.name).collect::<Vec<_>>();
        assert_eq!(matches("先成"), [3]);
        assert_eq!(matches("线成"), [0, 3]);
        assert_eq!(matches("先成"), [3]);
        assert_eq!(matches("线程"), [0, 3]);
        assert_eq!(matches("县城"), [3]);
    }

    #[test]
    fn a_passive_spelling_skips_distance_checks_but_retains_later_aliases() {
        let readings = Readings::default();
        let passive = Name { confirmed_only: true, ..Name::new("GreenRack") };
        let mut names = Names::new([passive.clone()], &readings);
        assert!(names.loose.is_empty());
        let found = names.closest(&readings.sounds("green rack"), "green rack");
        assert_eq!(found.len(), 1);
        assert!(found[0].same);
        assert!(names.closest(&readings.sounds("green rock"), "green rock").is_empty());
        let other = Name { heard: vec!["green rock".into()], ..Name::new("GreenRack") };
        let mut names = Names::new([passive, other], &readings);
        let found = names.closest(&readings.sounds("green rock"), "green rock");
        assert_eq!(found.len(), 1);
        assert!(!found[0].same);
    }

    #[test]
    fn ordinary_words_have_to_sound_right() {
        let docker = Name { known: 6.0, ..Name::new("Docker") };
        let hub = Name { known: 6.0, ..Name::new("GitHub") };
        let find = |name: &Name, heard: &str| {
            let sounds = Readings::default().sounds(heard);
            !Names::new([name.clone()], &Readings::default()).closest(&sounds, heard).is_empty()
        };
        assert!(find(&docker, "docker") && !find(&docker, "dogger"));
        assert!(find(&hub, "github") && find(&hub, "Git hub") && !find(&hub, "gift hub"));
        assert!(find(&Name { weight: 1.0, ..docker }, "dogger"));
    }

    #[test]
    fn phrase_aliases_have_the_same_scope_in_either_registration_order() {
        let readings = Readings::default();
        let plain = Name::new("River Trail");
        let edited = Name { heard: vec!["river tail".into()], ..plain.clone() };
        for pair in [[plain.clone(), edited.clone()], [edited, plain]] {
            let mut names = Names::new(pair, &readings);
            for text in ["river trail", "river tail"] {
                assert_eq!(names.closest(&readings.sounds(text), text).len(), 1);
            }
            assert!(names.closest(&readings.sounds("river train"), "river train").is_empty());
        }
        let brand = Name { weight: 3., heard: vec!["code box".into()], ..Name::new("Kotovox") };
        let mut names = Names::new([brand], &readings);
        assert_eq!(names.closest(&readings.sounds("code vox"), "code vox").len(), 1);
    }

    #[test]
    fn learned_mishearings_count_as_another_way_to_say_it() {
        let mut name = Name::new("niri");
        let sounds = Readings::default().sounds("Nero");
        assert!(Names::new([name.clone()], &Readings::default()).closest(&sounds, "Nero").is_empty());
        name.heard.push("Nero".into());
        let mut names = Names::new([Name::new("niri"), name], &Readings::default());
        assert_eq!(names.list().len(), 1);
        assert_eq!(names.closest(&sounds, "Nero"), [Match { name: 0, difference: 0.0, same: false }]);
        // Another name of the user is not one of them.
        let actually = Name { heard: vec!["Noctalia".into()], weight: 2.0, ..Name::new("actually") };
        let sounds = Readings::default().sounds("Noctalia");
        let find = |weight: f32| {
            let list = [actually.clone(), Name { weight, ..Name::new("Noctalia") }];
            Names::new(list, &Readings::default())
                .closest(&sounds, "noctalia")
                .iter()
                .map(|m| m.name)
                .collect()
        };
        let (mine, other): (Vec<usize>, Vec<usize>) = (find(2.0), find(0.0));
        assert_eq!((mine, other), (vec![1], vec![0, 1]));
    }
}
