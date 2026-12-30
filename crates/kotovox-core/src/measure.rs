//! Compact quantities used as temporary dictation hints. Only accept a
//! complete measurement, never a numeric fragment of a path or identifier.

const DIGITS: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

/// A character that can extend a numeric value in Mandarin or in digits.
pub fn numeric(c: char) -> bool {
    c.is_numeric() || DIGITS.contains(&c) || "十百千万亿两".contains(c)
}

// Generate the reading of a validated value. Never parse arbitrary speech
// into a number, round it or convert between scales.
fn spoken(value: &str) -> String {
    let (integer, fraction) = value.split_once('.').unwrap_or((value, ""));
    let mut text = String::new();
    let mut zero = false;
    for (i, digit) in integer.bytes().enumerate() {
        let power = integer.len() - i - 1;
        if digit == b'0' && integer.len() > 1 {
            zero = true;
            continue;
        }
        if zero {
            text.push('零');
            zero = false;
        }
        if !(i == 0 && digit == b'1' && power == 1) {
            text.push(DIGITS[(digit - b'0') as usize]);
        }
        text.push_str(["", "十", "百", "千"][power]);
    }
    if !fraction.is_empty() {
        text.push('点');
        text.extend(fraction.bytes().map(|d| DIGITS[(d - b'0') as usize]));
    }
    text
}

/// All readings of a validated value, along with the length of the
/// final spoken unit in bytes. Preserve the distinction between m and M.
pub fn readings(written: &str) -> Vec<(String, usize)> {
    let Some(m) = parse(written) else { return Vec::new() };
    let mut prefixes = vec![m.prefix.0];
    if !m.prefix.0.is_empty() {
        prefixes.push(m.prefix.1);
        match m.prefix.0 {
            "K" => prefixes.push("k"),
            "k" => prefixes.push("K"),
            _ => {}
        }
    }

    let mut out = Vec::new();
    let number = spoken(m.value);
    for value in [number.as_str(), m.value] {
        for prefix in &prefixes {
            out.push((format!("{value}{prefix}{}", m.unit), m.unit.len()));
        }
    }
    out
}

/// Only the unit may have been misheard. Require the same magnitude
/// and scale and the rest of the submitted sentence in the same place.
pub(crate) fn corrected(old: &str, written: &str, symbol: &str) -> bool {
    let sentence = old.trim_end_matches(|c: char| !c.is_alphanumeric());
    if sentence.is_empty() || written.contains(sentence) {
        return false;
    }
    let Some((before, after)) = written.split_once(symbol) else {
        return false;
    };
    if after.contains(symbol) {
        return false;
    }
    for (form, unit) in readings(symbol) {
        let number = &form[..form.len() - unit];
        for (at, _) in sentence.match_indices(number) {
            let end = at + form.len();
            if sentence
                .get(at + number.len()..end)
                .is_some_and(|s| s.chars().all(|c| matches!(c, '\u{3400}'..='\u{9fff}')))
                && before.ends_with(&sentence[..at])
                && after.starts_with(&sentence[end..])
            {
                return true;
            }
        }
    }
    false
}

struct Measure<'a> {
    value: &'a str,
    prefix: (&'a str, &'static str),
    unit: &'static str,
}

// Symbols are case sensitive apart from common variants of Hz and k.
const UNITS: &[(&str, &str)] = &[
    ("Hz", "赫兹"),
    ("bit", "比特"),
    ("bits", "比特"),
    ("B", "字节"),
    ("bps", "比特每秒"),
    ("dB", "分贝"),
    ("s", "秒"),
    ("V", "伏特"),
    ("W", "瓦特"),
    ("A", "安培"),
];

/// Whether a complete spoken word can represent a supported unit.
pub fn unit_reading(word: &str) -> bool {
    UNITS.iter().any(|(_, spoken)| *spoken == word)
}

/// Spoken name of a supported metric scale.
pub fn scale(c: char) -> Option<&'static str> {
    match c {
        'k' | 'K' => Some("千"),
        'M' => Some("兆"),
        'G' => Some("吉"),
        'T' => Some("太"),
        'm' => Some("毫"),
        _ => None,
    }
}

/// Whether a complete token is a short value and unit, suitable for a field hint.
pub fn valid(word: &str) -> bool {
    parse(word).is_some()
}

/// Restrict numeric hints to conventional unit symbols with a known reading.
/// A longer number is more likely to be an identifier or part of an address.
fn parse(word: &str) -> Option<Measure<'_>> {
    let i = word.find(|c: char| c.is_ascii_alphabetic())?;
    let (value, symbol) = word.split_at(i);
    let value = value.strip_suffix(' ').unwrap_or(value);
    let (whole, decimals) = value.split_once('.').unwrap_or((value, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !(1..=4).contains(&whole.len())
        || !digits(whole)
        || whole.len() > 1 && whole.starts_with('0')
        || decimals.len() > 3
        || !digits(decimals)
        || value.ends_with('.')
    {
        return None;
    }
    let prefix = scale(char::from(symbol.as_bytes()[0])).unwrap_or_default();
    let (letter, unit) = symbol.split_at(usize::from(!prefix.is_empty()));
    if unit == "dB" && !prefix.is_empty() {
        return None;
    }
    let symbol = if unit.eq_ignore_ascii_case("Hz") { "Hz" } else { unit };
    let (_, spoken) = UNITS.iter().find(|(a, _)| *a == symbol)?;
    Some(Measure { value, prefix: (letter, prefix), unit: spoken })
}

fn boundary(c: char) -> bool {
    !c.is_ascii() || c.is_ascii_whitespace() || ",;!?()[]{}<>|\"`".contains(c)
}

/// Only complete tokens can supply terms. A dot or colon at the end of
/// a sentence is different from one in a filename or address.
pub(crate) fn complete_left<'a>(left: &'a str, right: &str) -> &'a str {
    if right.is_empty()
        || right.starts_with(boundary)
        || right.strip_prefix(['.', ':']).is_some_and(|s| s.is_empty() || s.starts_with(boundary))
    {
        return left;
    }
    left.trim_end_matches(|c| !boundary(c))
}

/// Avoid learning a trailing fragment when the context limit cuts through an identifier.
pub(crate) fn tail(text: &str, limit: usize) -> &str {
    if limit == 0 {
        return "";
    }
    let Some((i, _)) = text.char_indices().rev().nth(limit - 1) else { return text };
    let tail = &text[i..];
    if i == 0 || text[..i].ends_with(boundary) {
        tail
    } else {
        tail.find(boundary).map_or("", |n| &tail[n..])
    }
}

/// Recognize standalone or paired specifications. Keep a single space
/// between digits and a symbol. Never take a suffix from a filesystem path.
pub fn in_text(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    let mut out = Vec::new();
    if text.bytes().any(|b| b.is_ascii_digit()) {
        let mut start = 0;
        for (end, c) in text.char_indices().filter(|(_, c)| boundary(*c)).chain([(text.len(), '\0')]) {
            let s = &text[start..end];
            if c == ' '
                && s.ends_with(|c: char| c.is_ascii_digit())
                && text[end + 1..].starts_with(|c: char| c.is_ascii_alphabetic())
            {
                continue;
            }
            start = end + c.len_utf8();
            let s = s.trim_end_matches(['.', ':']);
            if !s.starts_with(|c: char| c.is_ascii_digit()) {
                continue;
            }
            match s.split_once('/') {
                Some((a, b)) if parse(a).is_some() && parse(b).is_some() => out.extend([a, b]),
                None if parse(s).is_some() => out.push(s),
                _ => {}
            }
        }
    }
    out.into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantities_have_both_a_value_and_a_unit() {
        assert_eq!(spoken("1010.02"), "一千零一十点零二");
        assert_eq!(spoken("1001"), "一千零一");
        assert!(corrected("设置成四十八K个字吧。", "设置成48kHz吧。", "48kHz"));
        assert!(!corrected("设置成九十六K个字吧。", "设置成48kHz吧。", "48kHz"));
        assert!(!corrected("先听九十六K个字吧。", "找一下96kHz吧。", "96kHz"));
        assert!(!corrected("设置成四十八K个字吧。", "设置成四十八K个字吧。48kHz", "48kHz"));
        assert_eq!(in_text("24 bit/96 kHz 0.8 ms").collect::<Vec<_>>(), ["24 bit", "96 kHz", "0.8 ms"]);
        assert_eq!(tail("dir/48kHz 数据", 8), " 数据");
        let sentence = "数字 24bit/192kHz，44.1kHz，0.5ms 还有 12V。";
        assert_eq!(in_text(sentence).collect::<Vec<_>>(), ["24bit", "192kHz", "44.1kHz", "0.5ms", "12V"]);
        for text in [
            "",
            "/tmp/48kHz",
            "48kHz/x",
            "44.1.",
            "7",
            "v2.4GHz",
            "12V_3",
            "1..1V",
            "token=12V",
            "x@48kHz",
            "123456kHz",
            "044V",
            "1.1234V",
            "1.5kHz/file",
        ] {
            assert_eq!(in_text(text).count(), 0, "{text}");
        }
    }
}
