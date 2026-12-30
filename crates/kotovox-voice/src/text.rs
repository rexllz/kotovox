//! The user's own corrections. They always apply, whatever the models think.

/// Replaces what was heard by what was meant, ignoring case and spaces, on whole words only.
pub fn correct(text: &str, corrections: &[(String, String)]) -> String {
    let mut out = text.to_string();
    for (heard, right) in corrections {
        let heard: Vec<char> = heard.chars().filter(|c| *c != ' ').flat_map(char::to_lowercase).collect();
        let mut from = 0;
        while let Some((start, end)) = find(&out[from..], &heard).map(|(s, e)| (s + from, e + from)) {
            out.replace_range(start..end, right);
            from = start + right.len();
        }
    }
    out
}

fn find(text: &str, wanted: &[char]) -> Option<(usize, usize)> {
    let word = |c: char| c.is_ascii_alphanumeric();
    let mut before = ' ';
    for (start, first) in text.char_indices() {
        let inside = word(before) && word(first);
        before = first;
        if inside || first == ' ' {
            continue;
        }
        let mut left = wanted.iter();
        let mut next = left.next()?;
        let mut rest = text[start..].char_indices().peekable();
        while let Some((i, c)) = rest.next() {
            if c == ' ' {
                continue;
            }
            if !c.to_lowercase().eq([*next]) {
                break;
            }
            match left.next() {
                Some(n) => next = n,
                None if rest.peek().is_some_and(|&(_, after)| word(c) && word(after)) => break,
                None => return Some((start, start + i + c.len_utf8())),
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrections_replace_whole_words() {
        let list = [("clock code".to_string(), "Claude Code".to_string()), ("尼瑞".into(), "niri".into())];
        assert_eq!(correct("用Clock Code改，clockcode。", &list), "用Claude Code改，Claude Code。");
        assert_eq!(correct("clock coder", &list), "clock coder");
        assert_eq!(correct("aclock code", &list), "aclock code");
        assert_eq!(correct("尼瑞的配置尼瑞", &list), "niri的配置niri");
        let same = [("a".to_string(), "a a".to_string())];
        assert_eq!(correct("a b a", &same), "a a b a a");
    }
}
