// SPDX-License-Identifier: GPL-3.0-only
//
// Spelling-cost weights and syllable graph modeling are adapted and modified (2026) from
// Fcitx5 Nuiro by tsubaki39 (https://github.com/tsubaki39/fcitx5-nuiro, GPL-3.0-only),
// extended in Kotovox with adjacent-key typo swaps and extra-vowel penalties.

//! Turns typed keys into a graph of possible syllables.
//!
//! A [`Scheme`] is a table from key strings to syllables. Another language or keyboard layout
//! (Shuangpin, Zhuyin, romaji) needs only its own way to fill the table.

use crate::lexicon::SyllableId;
use std::collections::HashMap;

const SYLLABLE: f32 = 1.0;
const INITIAL: f32 = 5.0;
const COMPLETION: f32 = 2.0;
const TYPO: f32 = 2.8;
const FUZZY: f32 = 1.6;
/// A doubled vowel is also a valid syllable. Require strong evidence
/// before preferring the shorter interpretation over a literal spelling.
const EXTRA_VOWEL: f32 = 8.0;

/// Only horizontal QWERTY neighbours. Adjacent rows introduced extra false positives.
fn neighbours(key: u8) -> impl Iterator<Item = u8> {
    const ROWS: [&[u8]; 3] = [b"qwertyuiop", b"asdfghjkl", b"zxcvbnm"];
    ROWS.into_iter().flat_map(|row| row.windows(2)).filter_map(move |pair| match pair {
        [a, b] if *a == key => Some(*b),
        [a, b] if *b == key => Some(*a),
        _ => None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
/// Spelling variations accepted by the Pinyin keyboard.
pub struct Rules {
    /// `zg` for `zhong guo`
    pub initials: bool,
    /// Swapped letters, doubled keys and horizontal keyboard slips.
    pub typos: bool,
    /// `zh`/`z`, `ch`/`c`, `sh`/`s`
    pub retroflex: bool,
    /// `ng`/`n`
    pub nasal: bool,
    /// `n`/`l`
    pub nl: bool,
    /// `f`/`h`
    pub fh: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self { initials: true, typos: true, retroflex: false, nasal: false, nl: false, fh: false }
    }
}

impl Rules {
    /// All common regional confusions.
    pub fn fuzzy() -> Self {
        Self { retroflex: true, nasal: true, nl: true, fh: true, ..Self::default() }
    }
}

#[derive(Default, Debug, Clone, PartialEq)]
/// Readings associated with one spelling.
pub struct Form {
    /// Syllables this key string can mean, with the extra cost of each.
    pub readings: Vec<(SyllableId, f32)>,
    /// Cost of the cheapest reading including the syllable charge.
    pub cost: f32,
    /// The syllable is not finished: an initial, or the beginning of the last syllable.
    pub partial: bool,
}

#[derive(Default)]
/// Compiled lookup tables for complete and partial spellings.
pub struct Scheme {
    forms: HashMap<Box<str>, Form>,
    /// Allowed only at the end of the input, where typing continues.
    endings: HashMap<Box<str>, Form>,
    /// Ambiguous edits, allowed only between two fully spelled stretches.
    repairs: HashMap<Box<str>, Form>,
    longest: usize,
}

/// One syllable read from `start..end` of the input.
#[derive(Clone, Copy)]
pub struct Arc<'a> {
    /// First byte of the spelling.
    pub start: usize,
    /// Byte after the spelling and any following separators.
    pub end: usize,
    /// Cost of using this edge in the current graph.
    pub cost: f32,
    /// Possible readings and their relative penalties.
    pub form: &'a Form,
}

/// Ambiguous readings stay separate until the exact paths pass graph pruning.
#[derive(Default)]
pub(crate) struct Alternatives<'a> {
    doubled: Vec<Arc<'a>>,
}

impl<'a> Alternatives<'a> {
    /// The two literal edges must both survive. Protect dictionary words
    /// like "xie e" (邪恶) even when dropping the vowel could read fluently.
    pub(crate) fn add(self, arcs: &mut [Vec<Arc<'a>>], known: impl Fn(&Form, &Form) -> bool) {
        for mut extra in self.doubled {
            let at = extra.end - 1;
            let Some(first) = arcs[extra.start].iter().find(|a| a.end == at) else { continue };
            let Some(vowel) = arcs[at].iter().find(|a| a.end == extra.end) else { continue };
            if !known(first.form, vowel.form) {
                // Both literal edges have already been priced relative to the best path.
                extra.cost += first.cost + vowel.cost;
                arcs[extra.start].push(extra);
            }
        }
    }
}

fn insert(table: &mut HashMap<Box<str>, Form>, key: &str, id: SyllableId, cost: f32, partial: bool) {
    let form = table.entry(key.into()).or_insert_with(|| Form { cost: f32::INFINITY, ..Default::default() });
    if cost < form.cost {
        form.cost = cost;
        form.partial = partial;
    }
    match form.readings.iter_mut().find(|r| r.0 == id) {
        Some(r) => r.1 = r.1.min(cost),
        None => form.readings.push((id, cost)),
    }
}

impl Scheme {
    /// Full Pinyin as typed on a QWERTY keyboard.
    pub fn pinyin(syllables: &[String], rules: Rules) -> Self {
        let mut scheme = Self::default();
        let known: std::collections::HashSet<&str> = syllables.iter().map(String::as_str).collect();
        for (id, s) in (0..=SyllableId::MAX).zip(syllables) {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_lowercase()) {
                continue;
            }
            let mut form = |key: &str, cost, partial| insert(&mut scheme.forms, key, id, cost, partial);
            form(s, 0.0, false);
            let first = &s[..1];
            if s == "lve" || s == "nve" {
                form(&format!("{first}ue"), 0.0, false);
            }
            if s.len() > 1 && "jqxy".contains(first) && &s[1..2] == "u" {
                form(&format!("{first}v{}", &s[2..]), 0.0, false);
            }
            let digraph = s.len() > 1 && &s[1..2] == "h";
            if rules.initials && !"aeo".contains(first) {
                form(first, INITIAL, true);
                if digraph {
                    form(&s[..2], 2.0 * INITIAL + SYLLABLE, true);
                }
            }
            if rules.typos {
                if s.len() >= 2 {
                    let mut repair = |key: &str, cost| {
                        if !known.contains(key) {
                            insert(&mut scheme.repairs, key, id, cost, false);
                        }
                    };
                    // Swapping the initial and the vowel is especially ambiguous with English.
                    if !digraph {
                        let mut swapped = s.as_bytes().to_vec();
                        swapped.swap(0, 1);
                        repair(std::str::from_utf8(&swapped).unwrap(), TYPO);
                    }
                    for (i, c) in s.char_indices() {
                        let mut doubled = s.clone();
                        doubled.insert(i, c);
                        repair(&doubled, TYPO);
                        let mut missed = s.as_bytes().to_vec();
                        for other in neighbours(c as u8) {
                            missed[i] = other;
                            repair(std::str::from_utf8(&missed).unwrap(), TYPO + 1.0);
                        }
                    }
                }
                for i in (if digraph { 1 } else { 2 })..s.len() {
                    let mut swapped = s.clone().into_bytes();
                    swapped.swap(i - 1, i);
                    let swapped = String::from_utf8(swapped).unwrap();
                    if !known.contains(swapped.as_str()) {
                        form(&swapped, TYPO, false);
                    }
                }
                for (short, long) in [("iu", "iou"), ("ui", "uei"), ("un", "uen")] {
                    if let Some(head) = s.strip_suffix(short) {
                        form(&format!("{head}{long}"), 1.0, false);
                    }
                }
            }
            let rest = &s[1..];
            for (on, a, b) in [(rules.nl, "n", "l"), (rules.fh, "f", "h")] {
                if on && first == a {
                    form(&format!("{b}{rest}"), FUZZY, false);
                } else if on && first == b {
                    form(&format!("{a}{rest}"), FUZZY, false);
                }
            }
            if rules.retroflex && "zcs".contains(first) {
                let key = if digraph { format!("{first}{}", &s[2..]) } else { format!("{first}h{rest}") };
                form(&key, FUZZY, false);
            }
            if rules.nasal && s.ends_with("ng") {
                form(&s[..s.len() - 1], FUZZY, false);
            } else if rules.nasal && s.ends_with('n') {
                form(&format!("{s}g"), FUZZY, false);
            }
            for i in 2..s.len() {
                insert(&mut scheme.endings, &s[..i], id, COMPLETION, true);
            }
        }
        scheme.finish()
    }

    fn finish(mut self) -> Self {
        self.repairs.retain(|key, _| !self.forms.contains_key(key));
        for form in self.forms.values_mut().chain(self.endings.values_mut()).chain(self.repairs.values_mut())
        {
            for r in &mut form.readings {
                r.1 -= form.cost;
            }
            form.cost += SYLLABLE;
        }
        self.longest = self.forms.keys().map(|k| k.len()).max().unwrap_or(0);
        self
    }

    /// All syllables that can start at each position. `'` separates syllables.
    pub(crate) fn arcs(&self, raw: &str) -> (Vec<Vec<Arc<'_>>>, Alternatives<'_>) {
        let bytes = raw.as_bytes();
        let mut arcs: Vec<_> = (0..raw.len())
            .map(|start| {
                let mut out = Vec::new();
                for stop in start + 1..=(start + self.longest).min(raw.len()) {
                    if bytes[stop - 1] == b'\'' {
                        break;
                    }
                    let key = &raw[start..stop];
                    let end = skip_separators(bytes, stop);
                    let form = self
                        .forms
                        .get(key)
                        .or_else(|| (end == raw.len()).then(|| self.endings.get(key)).flatten());
                    if let Some(form) = form {
                        out.push(Arc { start, end, cost: form.cost, form });
                    }
                }
                out
            })
            .collect();

        let mut alternatives = Alternatives::default();
        if !self.repairs.is_empty() && raw.len() >= 4 && !raw.contains('\'') {
            self.repair(raw, &mut arcs, &mut alternatives);
        }
        (arcs, alternatives)
    }

    /// Only an isolated vowel can be an accidental repeat. Keep a
    /// vowel starting a longer syllable (e.g. "an" in "daan").
    fn doubled<'a>(
        &'a self,
        raw: &str,
        arcs: &mut [Vec<Arc<'a>>],
        left: &[bool],
        right: &[bool],
        positions: impl Iterator<Item = usize>,
        alternatives: &mut Alternatives<'a>,
    ) {
        let exact = |a: &Arc<'_>| a.cost == SYLLABLE && right[a.end];
        for at in positions {
            if !arcs[at].iter().any(|a| exact(a) && a.end == at + 1)
                || arcs[at].iter().any(|a| exact(a) && a.end > at + 1)
                || !arcs[at + 1].iter().any(|a| exact(a) && a.end > at + 2)
            {
                continue;
            }
            // The neighbouring syllables must also be complete. Keep
            // the exact path and add at most one competing path per edge.
            for start in at.saturating_sub(self.longest).max(2)..=at - 2 {
                if !left[start] || arcs[start].iter().any(|a| a.end == at + 1) {
                    continue;
                }
                if let Some(form) = self.forms.get(&raw[start..at]).filter(|f| f.cost == SYLLABLE) {
                    alternatives.doubled.push(Arc {
                        start,
                        end: at + 1,
                        cost: TYPO - SYLLABLE + EXTRA_VOWEL,
                        form,
                    });
                }
            }
        }
    }

    /// Require complete spellings around an ambiguous edit. A doubled
    /// final vowel can look like a separate, correctly spelled syllable.
    fn repair<'a>(&'a self, raw: &str, arcs: &mut [Vec<Arc<'a>>], alternatives: &mut Alternatives<'a>) {
        let n = raw.len();
        let mut left = vec![false; n + 1];
        left[0] = true;
        for (i, list) in arcs.iter().enumerate() {
            if left[i] {
                for a in list.iter().filter(|a| a.cost == SYLLABLE) {
                    left[a.end] = true;
                }
            }
        }
        // Leave two keys on each side and two for the repeated syllable.
        let mut repeated = (4..n.saturating_sub(2))
            .filter(|&i| {
                let b = raw.as_bytes()[i];
                matches!(b, b'a' | b'e' | b'o') && b == raw.as_bytes()[i - 1]
            })
            .peekable();
        if left[n] && repeated.peek().is_none() {
            return;
        }
        let mut right = vec![false; n + 1];
        right[n] = true;
        for i in (0..n).rev() {
            right[i] = arcs[i].iter().any(|a| a.cost == SYLLABLE && right[a.end]);
        }
        if left[n] {
            self.doubled(raw, arcs, &left, &right, repeated, alternatives);
            return;
        }
        // A swap across a boundary changes both syllables. Require two full
        // readings and never shadow an existing edge with the same endpoints.
        let mut swapped = raw.as_bytes().to_vec();
        for mid in 2..n - 1 {
            if swapped[mid - 1] == swapped[mid] {
                continue;
            }
            swapped.swap(mid - 1, mid);
            let fixed = std::str::from_utf8(&swapped).expect("ASCII keys");
            let exact = |key: &str| self.forms.get(key).filter(|f| f.cost == SYLLABLE);
            for start in mid.saturating_sub(self.longest)..=mid - 2 {
                if !left[start] || arcs[start].iter().any(|a| a.end == mid) {
                    continue;
                }
                let Some(first) = exact(&fixed[start..mid]) else { continue };
                for end in mid + 2..=(mid + self.longest).min(n) {
                    if !right[end] || arcs[mid].iter().any(|a| a.end == end) {
                        continue;
                    }
                    let Some(second) = exact(&fixed[mid..end]) else { continue };
                    let cost = SYLLABLE + TYPO / 2.0;
                    arcs[start].push(Arc { start, end: mid, cost, form: first });
                    arcs[mid].push(Arc { start: mid, end, cost, form: second });
                    break;
                }
            }
            swapped.swap(mid - 1, mid);
        }
        for (start, list) in arcs.iter_mut().enumerate().filter(|(i, _)| left[*i]) {
            for end in start + 2..=(start + self.longest + 1).min(n) {
                if !right[end] || (start == 0 && end == n) || list.iter().any(|a| a.end == end) {
                    continue;
                }
                if let Some(form) = self.repairs.get(&raw[start..end]) {
                    list.push(Arc { start, end, cost: form.cost, form });
                }
            }
        }
    }

    /// The lowest cost of reading exactly `keys` as syllables, or infinity.
    pub(crate) fn cost(&self, keys: &str) -> f32 {
        let mut best = vec![f32::INFINITY; keys.len() + 1];
        best[0] = 0.0;
        for start in 0..keys.len() {
            if best[start].is_finite() {
                for end in start + 1..=(start + self.longest).min(keys.len()) {
                    if let Some(form) = self.forms.get(&keys[start..end]) {
                        best[end] = best[end].min(best[start] + form.cost);
                    }
                }
            }
        }
        best[keys.len()]
    }
}

pub(crate) fn skip_separators(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at) == Some(&b'\'') {
        at += 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scheme(rules: Rules) -> Scheme {
        let list = ["a", "an", "lve", "ming", "ni", "xi", "xian", "zhong", "zong", "li"];
        Scheme::pinyin(&list.map(String::from), rules)
    }

    #[test]
    fn reads_full_partial_and_mistyped_syllables() {
        let s = scheme(Rules::default());
        assert_eq!(s.cost("xian"), 1.0);
        assert_eq!(s.cost("nixi"), 2.0);
        assert_eq!(s.cost("zhogn"), 3.8);
        assert_eq!(s.cost("lue"), 1.0);
        assert!(s.cost("nq").is_infinite());
        let ends = |raw: &str| s.arcs(raw).0[0].iter().map(|a| a.end).collect::<Vec<_>>();
        assert_eq!(ends("xian"), [1, 2, 4]);
        assert_eq!(ends("xi'an"), [1, 3]);
        assert_eq!(ends("zho"), [1, 2, 3]);
        assert_eq!(ends("zhoa"), [1, 2]);
    }

    #[test]
    fn repair_respects_boundaries_exact_spellings_and_the_opt_out() {
        let list = ["ni", "hao", "no", "wu", "shan"].map(String::from);
        let s = Scheme::pinyin(&list, Rules::default());
        let cost = |s: &Scheme, raw: &str| s.arcs(raw).0.iter().flatten().map(|a| a.cost).collect::<Vec<_>>();
        assert!(cost(&s, "wsuhan").iter().filter(|&&c| c == SYLLABLE + TYPO / 2.0).count() == 2);
        assert!(!cost(&s, "ws'uhan").contains(&(SYLLABLE + TYPO / 2.0)));
        assert!(!cost(&s, "nohao").contains(&(SYLLABLE + TYPO + 1.0)));
        assert!(cost(&s, "nihhao").contains(&(SYLLABLE + TYPO)));
        let off = Scheme::pinyin(&list, Rules { typos: false, ..Rules::default() });
        assert!(!cost(&off, "nihhao").contains(&(SYLLABLE + TYPO)));
        assert_eq!(neighbours(b'q').collect::<Vec<_>>(), b"w");
        assert_eq!(neighbours(b'g').collect::<Vec<_>>(), b"fh");
    }

    #[test]
    fn isolated_doubled_vowels_are_ranked_with_both_spellings_present() {
        let list =
            ["wu", "luo", "o", "zi", "da", "a", "nan", "an", "na", "e", "jie", "jiee"].map(String::from);
        let scheme = Scheme::pinyin(&list, Rules::default());
        let (mut arcs, extra) = scheme.arcs("wuluoozi");
        assert_eq!(extra.doubled.len(), 1);
        let cost = |graph: &[Vec<Arc<'_>>], start: usize, end: usize| {
            graph[start].iter().find(|a| a.end == end).unwrap().cost
        };
        assert!(!arcs[2].iter().any(|a| a.end == 6));
        extra.add(&mut arcs, |_, _| false);
        assert!((cost(&arcs, 2, 6) - (SYLLABLE + TYPO + EXTRA_VOWEL)).abs() < 1e-5);
        let (mut known, other) = scheme.arcs("wuluoozi");
        other.add(&mut known, |_, _| true);
        assert!(!known[2].iter().any(|a| a.end == 6));
        assert_eq!(cost(&arcs, 2, 5), SYLLABLE);
        assert_eq!(cost(&arcs, 5, 6), SYLLABLE);
        // Neither interpretation of "da a nan" and "da an an" may lose the a.
        for raw in ["wudaanan", "wuluo'ozi", "wuluoo", "luoozi", "wujieezi", "wuluozi"] {
            assert!(scheme.arcs(raw).1.doubled.is_empty(), "{raw}");
        }
        let off = Scheme::pinyin(&list, Rules { typos: false, ..Default::default() });
        assert!(off.arcs("wuluoozi").1.doubled.is_empty());
    }

    #[test]
    fn fuzzy_rules_are_optional() {
        assert!(scheme(Rules::default()).cost("zongming").is_finite());
        let id = |s: &Scheme, key: &str| s.forms[key].readings.len();
        assert_eq!(id(&scheme(Rules::default()), "zong"), 1);
        assert_eq!(id(&scheme(Rules::fuzzy()), "zong"), 2);
        assert_eq!(id(&scheme(Rules::fuzzy()), "ni"), 2);
        assert!(!scheme(Rules::default()).forms.contains_key("min"));
        assert!(scheme(Rules::fuzzy()).forms.contains_key("min"));
    }
}
