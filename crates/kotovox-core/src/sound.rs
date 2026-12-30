//! How words sound, roughly, in whatever script they are written.
//!
//! "Cotovox", "koto vox" and "kotovox" look different and sound the same, and 娜凯莉 is what
//! "Noctalia" sounds like to somebody who has never heard of it. Both scripts are therefore
//! turned into one small alphabet of sounds, written as letters:
//!
//! - `a e i o u` are vowels.
//! - `j c x` are the first sounds of *jam*, *chat* and *shop*, and also Pinyin zh/j, ch/q, sh/x.
//! - `q` is the end of *sing*. The other letters sound as one would expect.
//!
//! The rules need not be right about every word. What was heard and what was meant pass through
//! the same rules, so most mistakes cancel out.

use crate::lexicon::Lexicon;
use std::collections::{HashMap, HashSet};

/// The most sounds that are ever compared.
const LONGEST: usize = 40;

/// Appends the sounds of a Latin word. Parts in camel case are read one by one.
pub fn latin(word: &str, out: &mut Vec<u8>) {
    let b = word.as_bytes();
    let mut start = 0;
    for i in 1..=b.len() {
        let split = i == b.len()
            || b[i - 1].is_ascii_lowercase() && b[i].is_ascii_uppercase()
            || b[i].is_ascii_uppercase() && b.get(i + 1).is_some_and(u8::is_ascii_lowercase);
        if split {
            part(&b[start..i], out);
            start = i;
        }
    }
}

/// Appends the names of all letters, as in "A P I".
pub fn spelled(word: &str, out: &mut Vec<u8>) {
    const NAMES: [&str; 26] = [
        "ei", "bi", "si", "di", "i", "ef", "ji", "eic", "ai", "jei", "kei", "el", "em", "en", "o", "pi",
        "kiu", "ar", "es", "ti", "yu", "vi", "dabliu", "eks", "wai", "zi",
    ];
    for b in word.bytes().filter(u8::is_ascii_alphabetic) {
        out.extend_from_slice(NAMES[usize::from(b.to_ascii_lowercase() - b'a')].as_bytes());
    }
}

/// Whether people say the letters instead of the word.
pub fn is_initials(word: &str) -> bool {
    let vowel = |b: u8| b"aeiouyAEIOUY".contains(&b);
    word.len() <= 5 && (word.bytes().all(|b| b.is_ascii_uppercase()) || !word.bytes().any(vowel))
}

fn part(word: &[u8], out: &mut Vec<u8>) {
    let w: Vec<u8> = word.iter().filter(|b| b.is_ascii_alphabetic()).map(u8::to_ascii_lowercase).collect();
    if w.len() == 1 || is_initials(std::str::from_utf8(word).unwrap_or("")) && w.len() < 4 {
        return spelled(std::str::from_utf8(word).unwrap_or(""), out);
    }
    let mut i = 0;
    while i < w.len() {
        let (used, sounds) = rule(&w, i);
        for &s in sounds.as_bytes() {
            // Double letters are one sound.
            if out.last() != Some(&s) {
                out.push(s);
            }
        }
        i += used;
    }
}

/// The sound of the letters at `i`, and how many letters it covers.
fn rule(w: &[u8], i: usize) -> (usize, &'static str) {
    let (rest, first) = (&w[i..], i == 0);
    let vowel = |i: usize| w.get(i).is_some_and(|b| b"aeiouy".contains(b));
    let consonant = |i: usize| w.get(i).is_some_and(|b| !b"aeiouy".contains(b));
    let front = |i: usize| w.get(i).is_some_and(|b| b"eiy".contains(b));
    let ends = |s: &str| rest == s.as_bytes();
    for (spelling, sound) in [
        ("ough", "o"),
        ("augh", "o"),
        ("eigh", "ei"),
        ("tion", "xen"),
        ("sion", "xen"),
        ("igh", "ai"),
        ("tch", "c"),
        ("dge", "j"),
        ("sch", "sk"),
        ("our", "or"),
        ("sh", "x"),
        ("ph", "f"),
        ("th", "s"),
        ("wh", "w"),
        ("ck", "k"),
        ("qu", "kw"),
        ("ee", "i"),
        ("ea", "i"),
        ("oo", "u"),
        ("ou", "au"),
        ("oa", "o"),
        ("oi", "oi"),
        ("oy", "oi"),
        ("au", "o"),
        ("ai", "ei"),
        ("ay", "ei"),
        ("ew", "u"),
        ("eu", "u"),
        ("ae", "e"),
        ("nk", "qk"),
    ] {
        if rest.starts_with(spelling.as_bytes()) {
            return (spelling.len(), sound);
        }
    }
    if first {
        for (spelling, sound) in [("kn", "n"), ("wr", "r"), ("gn", "n"), ("x", "z"), ("y", "y")] {
            if rest.starts_with(spelling.as_bytes()) && rest.len() > spelling.len() {
                return (spelling.len(), sound);
            }
        }
    }
    if ends("ow") || ends("ows") {
        return (2, "o");
    }
    if ends("ue") || ends("ey") || ends("ie") {
        return (2, if rest[0] == b'u' { "u" } else { "i" });
    }
    // A silent "e" at the end makes the vowel before it say its own name.
    let long = consonant(i + 1)
        && w.get(i + 2) == Some(&b'e')
        && (i + 3 == w.len() || i + 4 == w.len() && b"sd".contains(&w[i + 3]));
    let silent = i > 1
        && consonant(i - 1)
        && (0..i - 1).any(vowel)
        && (ends("e") || (ends("es") || ends("ed")) && vowel(i - 2));
    let closed = consonant(i + 1) && !vowel(i + 2);
    let sound = match rest[0] {
        b'a' if rest.starts_with(b"aw") => return (2, "o"),
        b'a' if long => "ei",
        b'a' => "a",
        b'e' if silent => "",
        b'e' if long => "i",
        b'e' => "e",
        b'i' if long => "ai",
        b'i' => "i",
        b'o' if rest.starts_with(b"ow") => return (2, "au"),
        b'o' => "o",
        b'u' if closed => "a",
        b'u' => "u",
        b'y' if i > 0 && i + 1 == w.len() && !(0..i).any(vowel) => "ai",
        b'y' if vowel(i + 1) => "y",
        b'y' => "i",
        b'c' if rest.starts_with(b"ch") => {
            return (2, if rest.get(2).is_some_and(|b| b"rl".contains(b)) { "k" } else { "c" });
        }
        b'c' if front(i + 1) => "s",
        b'c' => "k",
        b'g' if rest.starts_with(b"gh") => return (2, if first { "g" } else { "" }),
        b'g' if front(i + 1) && !first => "j",
        b'n' if rest.starts_with(b"ng") && !vowel(i + 2) => return (2, "q"),
        b'w' if !vowel(i + 1) => "",
        b'x' => "ks",
        b'q' => "k",
        // The remaining consonants stand for themselves.
        other => {
            const PLAIN: &str = "abcdefghijklmnopqrstuvwxyz";
            let at = usize::from(other - b'a');
            &PLAIN[at..=at]
        }
    };
    (1, sound)
}

/// Appends the sounds of one Pinyin syllable without its tone.
pub fn syllable(pinyin: &str, out: &mut Vec<u8>) {
    let starts = [
        ("zh", "j"),
        ("ch", "c"),
        ("sh", "x"),
        ("j", "j"),
        ("q", "c"),
        ("x", "x"),
        ("c", "s"),
        ("yi", "i"),
        ("yu", "yu"),
        ("wu", "u"),
        ("y", "y"),
        ("w", "w"),
    ];
    let (used, start) = starts.into_iter().find(|(s, _)| pinyin.starts_with(s)).map_or_else(
        || {
            let n = usize::from(!pinyin.starts_with(['a', 'e', 'i', 'o', 'u', 'v']));
            (n.min(pinyin.len()), &pinyin[..n.min(pinyin.len())])
        },
        |(s, sound)| (s.len(), sound),
    );
    out.extend_from_slice(start.as_bytes());
    let end = &pinyin[used..];
    let sound = match end {
        "ang" => "aq",
        "eng" => "eq",
        "ong" => "oq",
        "ou" => "o",
        "iu" => "io",
        "ian" => "ien",
        "an" if start == "y" => "en",
        "iang" => "iaq",
        "ng" | "ing" if start == "i" || end == "ing" => {
            out.extend_from_slice(if start == "i" { b"q" } else { b"iq" });
            return;
        }
        "iong" => "ioq",
        "ui" => "uei",
        "un" => "uen",
        "uang" => "uaq",
        "v" => "yu",
        "ve" | "ue" => "yue",
        other => other,
    };
    out.extend_from_slice(sound.as_bytes());
}

/// The most common reading of every Chinese character.
#[derive(Default)]
pub struct Readings(HashMap<char, Vec<u8>>);

impl Readings {
    /// Collects the single characters of a dictionary.
    pub fn new(lexicon: &Lexicon) -> Self {
        let mut best: HashMap<char, (f32, usize)> = HashMap::new();
        for id in 0..lexicon.syllables().len() {
            let Some(node) = lexicon.child(0, id as u16) else { continue };
            for word in lexicon.words(node, 1) {
                let first = word.chars().next().and_then(|c| lexicon.chars().get(usize::from(c)));
                let Some(&c) = first else { continue };
                let entry = best.entry(c).or_insert((f32::MIN, id));
                if word.log_frequency > entry.0 {
                    *entry = (word.log_frequency, id);
                }
            }
        }
        let sounds = |id: usize| {
            let mut out = Vec::new();
            syllable(&lexicon.syllables()[id], &mut out);
            out
        };
        Self(best.into_iter().map(|(c, (_, id))| (c, sounds(id))).collect())
    }

    /// Use the reverse index for a short edit instead of rescanning the dictionary.
    pub fn within(lexicon: &Lexicon, texts: &[&str]) -> Self {
        let wanted: HashSet<char> = texts.iter().flat_map(|t| t.chars()).collect();
        let entries = wanted.into_iter().filter_map(|c| {
            let id = lexicon.readings(c).next()?;
            let mut sounds = Vec::new();
            syllable(&lexicon.syllables()[usize::from(id)], &mut sounds);
            Some((c, sounds))
        });
        Self(entries.collect())
    }

    /// Readings that are given as pairs of a character and Pinyin.
    pub fn from_pinyin(pairs: &[(char, &str)]) -> Self {
        let sounds = |pinyin: &str| {
            let mut out = Vec::new();
            syllable(pinyin, &mut out);
            out
        };
        Self(pairs.iter().map(|&(c, p)| (c, sounds(p))).collect())
    }

    /// The sounds of one character, if it has any.
    pub fn get(&self, c: char) -> Option<&[u8]> {
        self.0.get(&c).map(Vec::as_slice)
    }

    /// The sounds of any text. Characters nobody can read are left out.
    pub fn sounds(&self, text: &str) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            let letters = rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(rest.len());
            if letters > 0 {
                latin(&rest[..letters], &mut out);
                rest = &rest[letters..];
            } else {
                out.extend_from_slice(self.get(c).unwrap_or_default());
                rest = &rest[c.len_utf8()..];
            }
        }
        out
    }
}

/// How much two sounds differ, in tenths. Ten is "nothing in common".
const fn cost(a: u8, b: u8) -> u8 {
    const fn vowel(c: u8) -> bool {
        matches!(c, b'a' | b'e' | b'i' | b'o' | b'u')
    }
    if a == b {
        return 0;
    }
    let pair = if a < b { [a, b] } else { [b, a] };
    match pair {
        // Spoken with or without voice, which accents and noise change easily.
        [b'b', b'p'] | [b'd', b't'] | [b'g', b'k'] | [b'f', b'v'] | [b's', b'z'] | [b'c', b'j'] => 3,
        [b'v', b'w'] | [b'l', b'r'] | [b'n', b'q'] => 3,
        [b's', b'x'] | [b'j', b'z'] | [b'c', b'x'] | [b'j', b'x'] | [b'c', b's'] => 4,
        [b'b', b'v'] | [b'l', b'n'] | [b'm', b'n'] | [b'r', b'w'] | [b'l', b'w'] => 5,
        [b'f', b'h'] | [b'f', b'p'] | [b'h', b'k'] | [b'g', b'h'] | [b'm', b'q'] => 6,
        // Stops at the end of a word are hard to hear at all.
        [b'k', b't'] | [b'p', b't'] | [b'k', b'p'] | [b'd', b'g'] | [b'b', b'd'] | [b'b', b'g'] => 7,
        [b'i', b'y'] | [b'u', b'w'] => 1,
        [b'o', b'u'] | [b'a', b'e'] => 3,
        [b'a', b'o'] | [b'e', b'i'] => 4,
        [b'e', b'o'] | [b'a', b'u'] | [b'e', b'u'] | [b'i', b'u'] | [b'a', b'i'] | [b'i', b'o'] => 7,
        [x, y] if vowel(x) != vowel(y) => 14,
        _ => 10,
    }
}

/// Word matching compares the same small alphabet for every cell in
/// the distance table. Compile the rules once, keeping the byte API.
fn difference(a: u8, b: u8) -> u8 {
    static COST: [[u8; 26]; 26] = {
        let mut table = [[0; 26]; 26];
        let mut i = 0;
        while i < 26 {
            let mut j = 0;
            while j < 26 {
                table[i][j] = cost(b'a' + i as u8, b'a' + j as u8);
                j += 1;
            }
            i += 1;
        }
        table
    };
    if a.is_ascii_lowercase() && b.is_ascii_lowercase() {
        COST[usize::from(a - b'a')][usize::from(b - b'a')]
    } else {
        cost(a, b)
    }
}

/// How much is lost when a sound is missing, in tenths.
fn weight(sound: u8) -> u8 {
    match sound {
        b'e' | b'h' | b'y' | b'w' => 4,
        b'a' | b'i' | b'o' | b'u' | b'r' => 5,
        b't' | b'd' | b'n' | b'q' | b'l' => 6,
        _ => 8,
    }
}

/// How different two words sound: 0 for the same, and about 1 for every sound that differs.
/// Gives up above `limit`.
pub fn distance(heard: &[u8], meant: &[u8], limit: f32) -> Option<f32> {
    if heard.len() > LONGEST || meant.len() > LONGEST {
        return None;
    }
    let limit = (limit * 10.0) as u16;
    // Every sound without a partner costs something, so very different lengths need no table.
    if heard.len().abs_diff(meant.len()) as u16 * 4 > limit {
        return None;
    }
    let mut row = [0u16; LONGEST + 1];
    for (i, &b) in meant.iter().enumerate() {
        row[i + 1] = row[i] + u16::from(weight(b));
    }
    for &a in heard {
        let mut diagonal = row[0];
        row[0] += u16::from(weight(a));
        let mut best = row[0];
        for (i, &b) in meant.iter().enumerate() {
            let same = diagonal + u16::from(difference(a, b));
            diagonal = row[i + 1];
            row[i + 1] = same.min(diagonal + u16::from(weight(a))).min(row[i] + u16::from(weight(b)));
            best = best.min(row[i + 1]);
        }
        if best > limit {
            return None;
        }
    }
    let end = row[meant.len()];
    (end <= limit).then(|| f32::from(end) / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lookup_table_preserves_the_rules_for_every_byte_pair() {
        for a in 0..=u8::MAX {
            for b in 0..=u8::MAX {
                assert_eq!(difference(a, b), cost(a, b));
            }
        }
    }

    fn read(word: &str) -> String {
        let mut out = Vec::new();
        latin(word, &mut out);
        String::from_utf8(out).unwrap()
    }
    fn say(pinyin: &str) -> String {
        let mut out = Vec::new();
        pinyin.split(' ').for_each(|s| syllable(s, &mut out));
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn spellings_of_one_sound_agree() {
        assert_eq!(read("Cotovox"), read("kotovox"));
        assert_eq!(read("neary"), read("niri"));
        assert_eq!(read("LumaForge"), read("lumaforge"));
        assert_eq!([read("code"), read("codes"), read("knife")], ["kod", "kods", "naif"]);
        assert_eq!([read("make"), read("light"), read("shell")], ["meik", "lait", "xel"]);
        assert_eq!([read("API"), read("ssh"), read("HTMLParser")], ["eipiai", "eseseic", "htmlparser"]);
        assert_eq!([read("my"), read("fly"), read("yes")], ["mai", "flai", "yes"]);
    }

    #[test]
    fn pinyin_uses_the_same_sounds() {
        assert_eq!(say("ni li"), "nili");
        assert_eq!(say("zhang xiong"), "jaqxioq");
        assert_eq!(say("yi yin ying yan yang you"), "iiniqyenyaqyo");
        assert_eq!(say("wu wo guang lv lue jun"), "uwoguaqlyulyuejuen");
        assert_eq!(say(""), "");
    }

    #[test]
    fn distance_follows_the_ear() {
        let d = |a: &str, b: &str| distance(read(a).as_bytes(), read(b).as_bytes(), 9.0).unwrap();
        assert_eq!(d("kotovox", "Cotovox"), 0.0);
        assert!(d("codebox", "kotovox") < 2.0);
        assert!(d("codebox", "kotovox") < d("sandbox", "kotovox"));
        assert!(d("near", "niri") < d("never", "niri"));
        assert_eq!(distance(b"abc", b"abc", 0.0), Some(0.0));
        assert_eq!(distance(b"kotovoks", b"niri", 2.0), None);
        assert_eq!(distance(&[b'a'; 50], b"a", 90.0), None);
        // The order must not matter.
        assert_eq!(distance(b"nakali", b"noktalia", 9.0), distance(b"noktalia", b"nakali", 9.0));
    }
}
