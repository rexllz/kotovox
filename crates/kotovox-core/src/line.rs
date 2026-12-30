//! The line being written, as far as the keys tell.
//!
//! A terminal does not say what it shows. But every key passes through the input method first, so
//! the text can be worked out from them, until one comes whose effect nobody can know. Then the
//! line starts over from the cursor.

/// Longer lines lose their beginning.
const LONGEST: usize = 4096;

/// A key that moves the cursor or removes text the same way in every shell and text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    /// Removes the character after the cursor.
    Delete,
    /// To the start of the line.
    Home,
    /// To the end of the line.
    End,
    /// One word to the left.
    WordLeft,
    /// One word to the right.
    WordRight,
    /// Removes the word before the cursor.
    EraseWord,
    /// Removes the word after the cursor.
    EraseNextWord,
    /// Removes everything before the cursor.
    EraseToStart,
    /// Removes everything after the cursor.
    EraseToEnd,
}

/// Text on both sides of the cursor.
#[derive(Default)]
pub(crate) struct Line {
    before: String,
    after: String,
    /// True while we have followed the edits since the most recent dictation.
    pub tracking: bool,
    /// The line was empty when we began, so there is nothing else in it.
    whole: bool,
}

impl Line {
    pub fn before(&self) -> &str {
        &self.before
    }
    pub fn after(&self) -> &str {
        &self.after
    }

    pub fn insert(&mut self, text: &str) {
        self.before.push_str(text);
        if self.before.len() > LONGEST {
            let mut cut = self.before.len() - LONGEST / 2;
            while !self.before.is_char_boundary(cut) {
                cut += 1;
            }
            self.before.drain(..cut);
            self.whole = false;
            self.tracking = false;
        }
    }

    pub fn backspace(&mut self) {
        if self.before.pop().is_none() && !self.whole {
            self.lose();
        }
    }

    pub fn left(&mut self) {
        match self.before.pop() {
            Some(c) => self.after.insert(0, c),
            None if !self.whole => self.lose(),
            None => {}
        }
    }

    pub fn right(&mut self) {
        match self.after.chars().next() {
            Some(c) => {
                self.after.remove(0);
                self.before.push(c);
            }
            None if !self.whole => self.lose(),
            None => {}
        }
    }

    pub fn press(&mut self, stroke: Stroke) {
        match stroke {
            Stroke::Delete => {
                self.after.chars().next().map(|_| self.after.remove(0));
            }
            Stroke::Home if !self.whole => self.lose(),
            Stroke::Home => {
                self.before.push_str(&self.after);
                self.after = std::mem::take(&mut self.before);
            }
            Stroke::End if !self.whole && self.after.is_empty() => self.lose(),
            Stroke::End => self.before.push_str(&std::mem::take(&mut self.after)),
            Stroke::EraseToEnd => self.after.clear(),
            // Some shells remove the whole line, others only what is before the cursor.
            Stroke::EraseToStart if self.after.is_empty() => self.before.clear(),
            Stroke::EraseToStart => self.lose(),
            Stroke::WordLeft | Stroke::EraseWord => match self.word_before() {
                Some(start) => {
                    let word = self.before.split_off(start);
                    if stroke == Stroke::WordLeft {
                        self.after.insert_str(0, &word);
                    }
                }
                None => self.lose(),
            },
            Stroke::WordRight | Stroke::EraseNextWord => match self.word_after() {
                Some(end) => {
                    let rest = self.after.split_off(end);
                    let word = std::mem::replace(&mut self.after, rest);
                    if stroke == Stroke::WordRight {
                        self.before.push_str(&word);
                    }
                }
                None => self.lose(),
            },
        }
    }

    /// Where the word before the cursor starts. Programs only agree about words of plain letters
    /// between spaces. For Chinese, each has its own idea.
    fn word_before(&self) -> Option<usize> {
        let text = self.before.trim_end_matches(' ');
        let start = text.trim_end_matches(|c: char| c.is_ascii_alphanumeric()).len();
        let alone = text[..start].ends_with(' ') || start == 0 && self.whole;
        (start < text.len() && alone).then_some(start)
    }

    fn word_after(&self) -> Option<usize> {
        let spaces = self.after.len() - self.after.trim_start_matches(' ').len();
        let word = &self.after[spaces..];
        let end = word.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(word.len());
        // Some stop before the next space, and some after it.
        (end > 0 && end == word.len() && self.whole).then_some(spaces + end)
    }

    /// The line was sent, or the field was emptied.
    pub fn clear(&mut self) {
        *self = Self { whole: true, ..Self::default() };
    }

    /// The cursor is somewhere else, or the text changed in an unknown way.
    pub fn lose(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(before: &str, after: &str, whole: bool) -> Line {
        Line { before: before.into(), after: after.into(), whole, tracking: false }
    }
    fn press(before: &str, after: &str, strokes: &[Stroke]) -> String {
        let mut line = line(before, after, true);
        strokes.iter().for_each(|s| line.press(*s));
        format!("{}|{}", line.before, line.after)
    }

    #[test]
    fn a_word_in_the_middle_can_be_replaced() {
        let mut l = line("", "", true);
        l.insert("打开code box项目");
        (0..2).for_each(|_| l.left());
        (0..8).for_each(|_| l.backspace());
        l.insert("kotovox");
        // Holding the key longer than needed changes nothing.
        (0..9).for_each(|_| l.right());
        assert_eq!((l.before(), l.after()), ("打开kotovox项目", ""));
    }

    #[test]
    fn strokes_do_what_shells_do() {
        use Stroke::*;
        assert_eq!(press("ab cd", "ef", &[Home]), "|ab cdef");
        assert_eq!(press("ab", "cd", &[End]), "abcd|");
        assert_eq!(press("a", "中b", &[Delete]), "a|b");
        assert_eq!(press("a", "", &[Delete]), "a|");
        assert_eq!(press("用 code box ", "", &[EraseWord, EraseWord]), "用 |");
        assert_eq!(press("run it", "", &[WordLeft, WordLeft, EraseNextWord]), "|");
        assert_eq!(press("run it", "", &[WordLeft, WordRight]), "run it|");
        assert_eq!(press("a b", "c", &[EraseToEnd, EraseToStart]), "|");
    }

    #[test]
    fn it_starts_over_when_programs_disagree() {
        use Stroke::*;
        assert_eq!(press("打开code", "", &[EraseWord]), "|");
        assert_eq!(press("a-b", "", &[WordLeft]), "|");
        assert_eq!(press("a b", "c", &[EraseToStart]), "|");
        assert_eq!(press("a", " b c", &[WordRight]), "|");
        // There may be more text than what was seen.
        let mut l = line("ab", "", false);
        l.press(Home);
        assert_eq!((l.before(), l.after()), ("", ""));
        let mut l = line("a", "", false);
        (0..2).for_each(|_| l.left());
        assert_eq!((l.before(), l.after()), ("", ""));
        l.insert("b");
        assert_eq!(l.before(), "b");
    }

    #[test]
    fn very_long_lines_keep_their_end() {
        let mut l = line("", "", true);
        (0..LONGEST).for_each(|_| l.insert("字"));
        l.insert("尾");
        assert!(l.before().len() <= LONGEST && l.before().ends_with("字尾") && !l.whole);
    }
}
