//! What happens on each key: the behaviour users feel, shared by every platform.
//!
//! A frontend translates its key events to [`Key`], calls [`Session::key`] and shows the result.
//! There are no modes to learn: type, press space. Everything else is optional.

use crate::convert::{Candidate, Conversion, Converter, Options};
use crate::dictation::{self, Hints};
use crate::latin;
use crate::line::Line;
pub use crate::line::Stroke;
use crate::review::{Pending, Review};
use crate::revision::Revision;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Platform-independent input actions understood by a session.
pub enum Key {
    /// Typed character, including selection digits and punctuation.
    Char(char),
    /// Select the highlighted candidate.
    Space,
    /// Commit literal letters after any chosen parts.
    Enter,
    /// Discard the current composition.
    Escape,
    /// Delete a letter or restore the previous selection.
    Backspace,
    /// Removes a remembered choice from the list.
    Forget,
    /// Move the highlight forward by one.
    Next,
    /// Move the highlight back by one.
    Previous,
    /// Left arrow: like [`Key::Previous`], or the cursor moves.
    Left,
    /// Right arrow: like [`Key::Next`], or the cursor moves.
    Right,
    /// Editing keys belong to the application, but they say what the line looks like now.
    Edit(Stroke),
    /// Advance to the next page.
    PageDown,
    /// Return to the previous page.
    PageUp,
}

#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
/// Formatting applied when committing text.
pub struct Style {
    /// Puts a space between Chinese and Latin text.
    pub spacing: bool,
    /// Turns `,` into `，` and so on, except after letters and digits.
    pub punctuation: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self { spacing: false, punctuation: true }
    }
}

/// A snapshot of the input field. Only the left side is language model context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surrounding<'a> {
    /// The application reports it.
    Known(&'a str),
    /// The application also reports what follows the cursor. Only used to check edits.
    Field {
        /// Text before the cursor, available for ranking and for comparing edits.
        before: &'a str,
        /// Text after the cursor on the same line, used only to complete an edit.
        after: &'a str,
    },
    /// The application cannot, for example a terminal. Recent commits are used instead.
    Unknown,
    /// The protocol cannot report sensitive fields. Allow composition but
    /// use only built-in vocabulary and never learn from this input.
    Transient,
    /// Passwords: use nothing, remember nothing.
    Private,
}

/// A part of the input that was already chosen.
struct Chosen {
    text: String,
    keys: String,
    splits: Vec<u8>,
    remember: bool,
}

struct Dictation {
    at: Instant,
    text: String,
    turn: u64,
    revised: bool,
    tracked: bool,
}

#[derive(Default)]
/// Composition and recent context for one input field.
pub struct Session {
    keys: String,
    transient: bool,
    chosen: Vec<Chosen>,
    conversion: Conversion,
    highlighted: usize,
    /// The current line, for applications that do not report it.
    line: Line,
    /// The application has told us about its text. Some say that they can, and never do.
    reports: bool,
    /// The end of what was sent before.
    earlier: std::collections::VecDeque<(Instant, String)>,
    /// Dictations in this field that can still be corrected.
    dictated: Vec<Dictation>,
    feedback: Vec<dictation::Feedback>,
    pending: Option<Pending>,
    reviews: Vec<Review>,
    topic: crate::topic::Topic,
    quote_open: [bool; 2],
    /// Search and candidate display limits.
    pub options: Options,
    /// Spacing and punctuation preferences.
    pub style: Style,
}

/// The result of one key.
#[derive(Debug, Default, PartialEq)]
pub struct Reaction {
    /// The key was used. Otherwise the application should get it.
    pub handled: bool,
    /// Text for the frontend to insert, if any.
    pub commit: Option<String>,
}

/// The language model does not look further back.
const RECENT: usize = 128;
/// After this long, a dictation is not corrected any more, and a conversation is over.
const LATER: Duration = Duration::from_secs(600);
/// Retain two adjacent lines as prose. Older topics need independent evidence.
const LINES: usize = 2;
/// So many dictations in one line can be corrected afterwards.
const DICTATIONS: usize = crate::topic::TURNS;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Check {
    Switch,
    Continue,
    Submit,
}

/// The last characters of a text.
fn end_of(text: &str, count: usize) -> &str {
    &text[text.char_indices().rev().nth(count - 1).map_or(0, |(i, _)| i)..]
}

impl Session {
    /// Whether no keys or intermediate selections are pending.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.chosen.is_empty()
    }
    /// Current ranked choices, including later pages.
    pub fn candidates(&self) -> &[Candidate] {
        &self.conversion.candidates
    }
    /// Zero-based selection index across all pages.
    pub fn highlighted(&self) -> usize {
        self.highlighted
    }

    /// Chosen text followed by the remaining keys, with a gap between syllables.
    pub fn preedit(&self) -> String {
        let mut out: String = self.chosen.iter().map(|c| c.text.as_str()).collect();
        let mut from = 0;
        for &to in &self.conversion.boundaries {
            if from > 0 && !out.ends_with('\'') {
                out.push(' ');
            }
            out.push_str(&self.keys[from..to]);
            from = to;
        }
        out.push_str(&self.keys[from..]);
        out
    }

    /// Drops the composition, for example when the focus moves away.
    pub fn reset(&mut self) {
        self.keys.clear();
        self.chosen.clear();
        self.conversion = Conversion::default();
        self.highlighted = 0;
    }

    /// Also forgets the text committed so far. Call it when another text field gets the focus.
    pub fn forget_context(&mut self) {
        self.cursor_moved();
        self.dictated.clear();
        self.feedback.clear();
        self.pending = None;
        self.reviews.clear();
        self.topic = Default::default();
        self.earlier.clear();
    }

    /// Leaves no trace of anything.
    pub fn forget_everything(&mut self) {
        self.reset();
        self.forget_context();
    }

    /// The cursor is somewhere else, but the user can still be editing the last dictation.
    pub fn cursor_moved(&mut self) {
        self.line.lose();
        self.quote_open = [false; 2];
    }

    /// Text put into the application by other means.
    pub fn note_commit(&mut self, text: &str) {
        self.line.insert(text);
    }

    /// Text from voice input. Only what was really put into this field can be corrected later.
    pub fn note_dictation(&mut self, text: &str) {
        self.note_voice_turn(text, 0);
    }

    /// Associate a submitted result with its in-memory acoustic features. Zero disables feedback.
    pub fn note_voice_turn(&mut self, text: &str, turn: u64) {
        self.note_recording(text, turn, 0, Surrounding::Unknown);
    }

    /// Remember a committed microphone turn. Each nonzero ID enables one independent
    /// feedback channel. The field snapshot precedes insertion of the transcript.
    pub fn note_recording(&mut self, text: &str, turn: u64, sample: u64, field: Surrounding<'_>) {
        if matches!(field, Surrounding::Private | Surrounding::Transient) {
            self.forget_everything();
            return;
        }
        let previous = self.pending.take();
        if sample != 0 {
            let (before, after) = match self.believe(field) {
                Surrounding::Field { before, after } => (before, after),
                Surrounding::Known(s) => (s, ""),
                _ => (self.line.before(), self.line.after()),
            };
            self.pending = Pending::add(previous, before, after, text, sample);
        }
        // A fresh turn can be followed even if a paste interrupted an earlier one.
        if !self.line.tracking {
            for earlier in &mut self.dictated {
                earlier.tracked = false;
            }
        }
        self.line.tracking = true;
        self.note_commit(text);
        if self.dictated.len() == DICTATIONS {
            self.dictated.remove(0);
        }
        let at = Instant::now();
        self.topic.observe(at, text);
        self.dictated.push(Dictation { at, text: text.into(), turn, revised: false, tracked: true });
    }

    /// Send each confirmed correction to the speech process at most once.
    pub fn take_feedback(&mut self) -> Vec<dictation::Feedback> {
        std::mem::take(&mut self.feedback)
    }

    /// Drain the opted-in substitutions, separately from acoustic feedback.
    pub fn take_reviews(&mut self) -> Vec<Review> {
        std::mem::take(&mut self.reviews)
    }

    /// What the application says, unless it has never said anything.
    fn believe<'a>(&mut self, around: Surrounding<'a>) -> Surrounding<'a> {
        self.reports |= match around {
            Surrounding::Known(text) => !text.is_empty(),
            Surrounding::Field { before, after } => !before.is_empty() || !after.is_empty(),
            _ => false,
        };
        match around {
            Surrounding::Known(_) | Surrounding::Field { .. } if !self.reports => Surrounding::Unknown,
            _ => around,
        }
    }

    fn before<'a>(&'a self, around: Surrounding<'a>) -> &'a str {
        match around {
            Surrounding::Known(text) | Surrounding::Field { before: text, .. } => text,
            Surrounding::Unknown => self.line.before(),
            Surrounding::Private | Surrounding::Transient => "",
        }
    }

    fn after<'a>(&'a self, around: Surrounding<'a>) -> &'a str {
        if let Surrounding::Field { after, .. } = around {
            return after.split('\n').next().unwrap_or_default();
        }
        // With a prefix-only frontend, trust our own suffix only while still in sync.
        let followed = around == Surrounding::Unknown
            || !self.line.before().is_empty() && self.before(around).ends_with(self.line.before());
        if followed { self.line.after() } else { "" }
    }

    /// A click or paste can change both halves without a single editing key.
    fn written(&self, around: Surrounding<'_>) -> String {
        let before = self.before(around);
        let left = if matches!(around, Surrounding::Field { .. }) {
            before.rsplit('\n').next().unwrap_or_default()
        } else {
            before
        };
        [left, self.after(around)].concat()
    }

    // The right side can disqualify a fragment, never supply text to the next recording.
    fn spoken_prefix<'a>(&'a self, around: Surrounding<'a>) -> &'a str {
        crate::measure::complete_left(self.before(around), self.after(around))
    }

    /// Going to another input method in the same focused field. Review any completed
    /// edit, but don't count an unchanged word as sent. Stop guessing the cursor position.
    pub fn suspend(&mut self, around: Surrounding<'_>, converter: &mut Converter) -> bool {
        if around == Surrounding::Private {
            self.enter_private(converter);
            return false;
        }
        if around == Surrounding::Transient {
            self.forget_context();
            converter.clear_context();
            return false;
        }
        let around = self.believe(around);
        if self.is_empty() && around != Surrounding::Unknown {
            self.review(around, converter, Check::Switch);
        }
        self.cursor_moved();
        if around == Surrounding::Unknown {
            self.dictated.clear();
            self.pending = None;
        }
        !self.dictated.is_empty()
    }

    /// Looks at what became of the dictations in this line, and learns the words that were
    /// corrected. Only a tracked submission can vouch for the unchanged words.
    fn review(&mut self, around: Surrounding<'_>, converter: &mut Converter, check: Check) {
        // After an unknown edit, the next word typed in a terminal might
        // be anywhere. A real field snapshot can still recover the position.
        self.dictated.retain(|d| {
            d.at.elapsed() < LATER && (around != Surrounding::Unknown || d.tracked && self.line.tracking)
        });
        let sent = check == Check::Submit;
        if self.dictated.is_empty() || around == Surrounding::Private {
            self.pending = None;
            // For a typed undo the cursor may be anywhere in the word.
            // A matching prefix of a longer line does not count.
            if sent && around != Surrounding::Private && self.topic.whole().is_some() {
                self.topic.accept_literal(&self.written(around));
            }
            return;
        }
        let written = self.written(around);
        if check != Check::Switch
            && let Some(pending) = &mut self.pending
        {
            pending.compare(&written, &converter.lexicon, sent, &mut self.reviews);
        }
        if sent {
            self.topic.accept_literal(&written);
        }
        let one_turn = self.dictated.len() == 1;
        for Dictation { at, text: dictated, turn, revised, tracked } in &mut self.dictated {
            let revision = Revision::new(dictated, &written, &converter.lexicon, &converter.latin);
            // A common character is too ambiguous for permanent memory. Only
            // consider the whole word after submission of one original turn.
            if sent
                && one_turn
                && !*revised
                && revision.changes.is_empty()
                && let Some(word) = dictation::WholeWord::submitted(dictated, &written, &converter.lexicon)
            {
                self.topic.prefer(*at, word);
            }
            self.topic.revise(*at, &revision.changes, dictated, &written);
            // Word positions are reliable only relative to the original
            // turn. Subsequent snapshots may have shifted or removed text.
            let anchored = one_turn && sent && !*revised && revision.changes.len() == 1;
            for change in &revision.changes {
                let case_only = change.heard.eq_ignore_ascii_case(&change.meant);
                for name in latin::words_in(&change.meant).filter(|n| dictation::is_name(n)) {
                    // Words of the dictionary need no help, unless they are written in a new way.
                    let marked = name.bytes().skip(1).any(|b| b.is_ascii_uppercase());
                    let known = converter.memory.get(&name.to_ascii_lowercase());
                    // Switching back to a previous style should restore that
                    // spelling to the front of the typed names as well.
                    let refresh = if case_only
                        && let Some(current) = known.iter().find(|k| k.splits.len() == 1 && k.text.is_ascii())
                    {
                        current.text != name
                    } else {
                        (marked || !converter.latin.contains(name)) && !known.iter().any(|k| k.text == name)
                    };
                    if refresh {
                        learn(converter, &name.to_ascii_lowercase(), name, &[name.len() as u8]);
                    }
                }
                converter.corrected(&written[..change.at], change);
                // Identical pronunciations need textual context, not another audio example.
                if *turn != 0
                    && !case_only
                    && change.difference > 0.0
                    && converter.memory.confirmed(&change.heard, &change.meant)
                    && let Some(feedback) = change.feedback(*turn, dictated, &written, anchored)
                {
                    self.feedback.push(feedback);
                }
            }
            // After a paste or a layout switch the client may still be reporting
            // the original text. Learn visible changes but don't use an unchanged
            // snapshot as evidence against an earlier correction.
            if sent && *tracked && self.line.tracking {
                revision.kept.iter().for_each(|text| converter.memory.heard_right(text));
            }
            *revised |= *dictated != revision.text;
            *dictated = revision.text;
        }
        if sent {
            self.dictated.clear();
            self.pending = None;
        }
    }

    /// Collects what helps to understand the next recording.
    pub fn speech_hints(&mut self, around: Surrounding<'_>, converter: &mut Converter) -> Hints {
        if matches!(around, Surrounding::Private | Surrounding::Transient) {
            self.enter_private(converter);
            return Hints::default();
        }
        let around = self.believe(around);
        self.review(around, converter, Check::Continue);
        let mut hints = Hints::from_memory(&converter.memory);
        (hints.topic, hints.strengths) = self.topic.hints(LATER, &converter.lexicon, &converter.latin);
        hints.whole = self.topic.whole().cloned();
        let before = self.spoken_prefix(around);
        // Names from a dictation can be mistakes, and must not confirm themselves.
        let mut line = before.rsplit('\n').next().unwrap_or_default().to_string();
        for d in &self.dictated {
            line = line.replace(d.text.trim_end_matches(|c: char| !c.is_alphanumeric()), " ");
        }
        hints.add_nearby(&line, &converter.latin);
        hints.before = self.context(before);
        hints
    }

    /// The line went to the application, and an empty one follows.
    fn send(&mut self, around: Surrounding<'_>, dictated: bool) {
        let before = self.spoken_prefix(around);
        let line = (!dictated).then(|| {
            crate::measure::tail(before.rsplit('\n').next().unwrap_or_default(), crate::topic::CHARS)
                .to_owned()
        });
        let multiline = before.contains('\n');
        let text = crate::measure::tail(before, dictation::BEFORE).to_owned();
        if let Some(line) = line {
            self.topic.typed(&line);
        }
        self.cursor_moved();
        self.line.clear();
        if multiline {
            self.earlier.clear();
        }
        if !text.is_empty() {
            if self.earlier.len() == LINES {
                self.earlier.pop_front();
            }
            self.earlier.push_back((Instant::now(), text));
        }
    }

    /// The text that leads up to the cursor, with what was sent before it.
    fn context(&self, before: &str) -> String {
        let mut text = String::new();
        // A text of several lines already contains what came earlier.
        if !before.contains('\n') {
            for (_, earlier) in self.earlier.iter().filter(|(at, _)| at.elapsed() < LATER) {
                text.push_str(earlier);
                text.push('\n');
            }
        }
        text.push_str(before);
        let mut out = String::with_capacity(text.len());
        for line in text.split('\n').map(str::trim_start).filter(|l| !l.is_empty()) {
            // The end of a line ends the sentence.
            if out.ends_with(|c: char| c.is_alphanumeric()) {
                out.push('。');
            }
            out.push_str(line);
        }
        if before.is_empty() || before.ends_with('\n') {
            out.truncate(out.trim_end().len());
            if out.ends_with(|c: char| c.is_alphanumeric()) {
                out.push('。');
            }
        }
        crate::measure::tail(&out, dictation::BEFORE).into()
    }

    /// Discard any pending text when a field turns sensitive, even without a focus change.
    pub fn enter_private(&mut self, converter: &mut Converter) {
        self.forget_everything();
        converter.clear_context();
    }

    // The same policy covers keyboard and mouse selection. Keep only the
    // active composition on transports without a field sensitivity signal.
    fn input(
        &mut self,
        around: Surrounding<'_>,
        converter: &mut Converter,
        apply: impl FnOnce(&mut Self, Surrounding<'_>, &mut Converter) -> Reaction,
    ) -> Reaction {
        if around == Surrounding::Private {
            self.enter_private(converter);
            return Reaction::default();
        }
        let transient = around == Surrounding::Transient;
        if self.transient != transient {
            self.forget_everything();
            self.transient = transient;
        }
        if transient {
            self.forget_context();
        }
        let around = self.believe(around);
        let result = apply(self, around, converter);
        if around == Surrounding::Transient {
            self.forget_context();
            if self.is_empty() {
                converter.clear_context();
            }
        }
        result
    }

    /// Apply a key. Sensitive fields receive the original event directly.
    pub fn key(&mut self, key: Key, around: Surrounding<'_>, converter: &mut Converter) -> Reaction {
        self.input(around, converter, |s, field, c| s.press(key, field, c))
    }

    fn press(&mut self, key: Key, around: Surrounding<'_>, converter: &mut Converter) -> Reaction {
        let used = Reaction { handled: true, commit: None };
        if self.is_empty() {
            return match key {
                Key::Char(c) if c.is_ascii_alphabetic() => {
                    self.keys.push(c);
                    self.update(around, converter);
                    used
                }
                Key::Char(c) => match self.punctuation(c, around) {
                    Some(text) => self.commit(text, around),
                    None => {
                        if !c.is_control() {
                            self.note_commit(c.encode_utf8(&mut [0; 4]));
                        }
                        Reaction::default()
                    }
                },
                Key::Space => {
                    self.note_commit(" ");
                    Reaction::default()
                }
                Key::Backspace => {
                    self.line.backspace();
                    Reaction::default()
                }
                Key::Left => {
                    self.line.left();
                    Reaction::default()
                }
                Key::Right => {
                    self.line.right();
                    Reaction::default()
                }
                Key::Edit(stroke) => {
                    self.line.press(stroke);
                    Reaction::default()
                }
                Key::Enter => {
                    // The application is about to send this line and clear it.
                    let dictated = !self.dictated.is_empty();
                    self.review(around, converter, Check::Submit);
                    self.send(around, dictated);
                    Reaction::default()
                }
                Key::Next | Key::Previous | Key::PageUp | Key::PageDown => {
                    self.cursor_moved();
                    Reaction::default()
                }
                Key::Escape | Key::Forget => {
                    self.cursor_moved();
                    Reaction::default()
                }
            };
        }
        let page = self.options.page.max(1);
        let count = self.candidates().len();
        match key {
            Key::Char(c) if c.is_ascii_alphabetic() || c == '\'' => {
                self.keys.push(c);
                self.update(around, converter);
            }
            Key::Char(c @ '1'..='9') if (c as usize - '1' as usize) < page => {
                let index = self.highlighted / page * page + (c as usize - '1' as usize);
                return self.select(index, around, converter);
            }
            Key::Char('-') => self.turn(false),
            Key::Char('=') => self.turn(true),
            Key::PageUp => self.turn(false),
            Key::PageDown => self.turn(true),
            Key::Next | Key::Right => self.highlighted = (self.highlighted + 1).min(count.saturating_sub(1)),
            Key::Previous | Key::Left => self.highlighted = self.highlighted.saturating_sub(1),
            Key::Edit(_) => return Reaction::default(),
            Key::Space => return self.select(self.highlighted, around, converter),
            Key::Enter => {
                // Exactly what was typed. New words such as `xremap` are remembered.
                let text: String =
                    self.chosen.iter().map(|c| c.text.as_str()).chain([self.keys.as_str()]).collect();
                if around != Surrounding::Transient && self.chosen.is_empty() && self.keys.len() > 2 {
                    let keys = self.keys.to_ascii_lowercase();
                    let listed = self.candidates().first().is_some_and(|c| c.text == self.keys);
                    // The first candidate can be a name borrowed from this line or a
                    // technical spelling the user is choosing repeatedly.
                    if !listed
                        || !converter.latin.contains(&self.keys)
                        || !converter.memory.get(&keys).is_empty()
                        || (self.keys.bytes().any(|b| b.is_ascii_uppercase())
                            && converter.latin.likely_name(&self.keys))
                    {
                        learn(converter, &keys, &self.keys, &[keys.len() as u8]);
                    }
                }
                return self.commit(text, around);
            }
            Key::Escape => self.reset(),
            Key::Backspace => {
                if self.keys.is_empty() || (!self.chosen.is_empty() && self.conversion.boundaries.is_empty())
                {
                    self.undo();
                } else {
                    self.keys.pop();
                    if self.keys.is_empty() {
                        self.undo();
                    }
                }
                self.update(around, converter);
            }
            Key::Forget => {
                if around != Surrounding::Transient
                    && let Some(c) = self.candidates().get(self.highlighted).cloned()
                {
                    let keys = self.keys[..c.consumed].to_ascii_lowercase();
                    if converter.memory.forget(&keys, &c.text) {
                        converter.refresh_learned();
                        self.update(around, converter);
                    }
                }
            }
            Key::Char(c) => {
                // Punctuation ends the sentence: take the best candidate and add the mark.
                let mut text = String::new();
                while !self.is_empty() {
                    if let Some(t) = self.select(self.highlighted, around, converter).commit {
                        text = t;
                    }
                }
                let mark = self.punctuation(c, Surrounding::Unknown).unwrap_or_else(|| c.to_string());
                self.note_commit(&mark);
                return Reaction { handled: true, commit: Some(text + &mark) };
            }
        }
        used
    }

    /// Picks a candidate, also by mouse.
    pub fn choose(&mut self, index: usize, around: Surrounding<'_>, converter: &mut Converter) -> Reaction {
        self.input(around, converter, |s, field, c| s.select(index, field, c))
    }

    fn select(&mut self, index: usize, around: Surrounding<'_>, converter: &mut Converter) -> Reaction {
        if self.is_empty() {
            return Reaction::default();
        }
        let Some(c) = self.candidates().get(index).cloned() else {
            if self.candidates().is_empty() {
                let text = self.chosen.iter().map(|c| c.text.as_str()).chain([self.keys.as_str()]).collect();
                return self.commit(text, around);
            }
            return Reaction { handled: true, commit: None };
        };
        let rest = self.keys.split_off(c.consumed);
        let keys = std::mem::replace(&mut self.keys, rest);
        // Preserve case for undo and wait until commit before learning any selection.
        let remember =
            !self.transient && (index > 0 || !converter.memory.get(&keys.to_ascii_lowercase()).is_empty());
        self.chosen.push(Chosen { text: c.text, keys, splits: c.splits, remember });
        if !self.keys.is_empty() {
            self.update(around, converter);
            return Reaction { handled: true, commit: None };
        }
        if around != Surrounding::Transient {
            self.remember_selection(converter);
        }
        let text = self.chosen.iter().map(|c| c.text.as_str()).collect();
        self.commit(text, around)
    }

    fn remember_selection(&self, converter: &mut Converter) {
        for part in &self.chosen {
            if part.remember {
                learn(converter, &part.keys.to_ascii_lowercase(), &part.text, &part.splits);
            }
            // A complete name deliberately typed with capitals can be inside a mixed sentence.
            // Ignore completions, automatic capitalization and ordinary lowercase Pinyin.
            for name in latin::words_in(&part.text) {
                if name.bytes().any(|b| b.is_ascii_uppercase())
                    && part.keys.contains(name)
                    && !(part.remember && part.text == name)
                    && converter.latin.likely_name(name)
                {
                    learn(converter, &name.to_ascii_lowercase(), name, &[name.len() as u8]);
                }
            }
        }
        if self.chosen.len() > 1
            && self.chosen.iter().map(|p| p.keys.len()).sum::<usize>() <= crate::MAX_INPUT
        {
            // Parts chosen one by one form a new word.
            let (mut keys, mut text, mut splits) = (String::new(), String::new(), Vec::new());
            for part in &self.chosen {
                splits.extend(part.splits.iter().map(|&s| s + keys.len() as u8));
                keys.push_str(&part.keys);
                text.push_str(&part.text);
            }
            learn(converter, &keys.to_ascii_lowercase(), &text, &splits);
        }
    }

    fn commit(&mut self, text: String, around: Surrounding<'_>) -> Reaction {
        self.reset();
        let mut out = String::with_capacity(text.len() + 4);
        if self.style.spacing {
            let mut previous = self.before(around).chars().last();
            for c in text.chars() {
                if previous.is_some_and(|p| {
                    (chinese(p) && c.is_ascii_alphanumeric()) || (p.is_ascii_alphanumeric() && chinese(c))
                }) {
                    out.push(' ');
                }
                out.push(c);
                previous = Some(c);
            }
        } else {
            out = text;
        }
        if around != Surrounding::Private {
            self.note_commit(&out);
        }
        Reaction { handled: true, commit: Some(out) }
    }

    fn undo(&mut self) {
        if let Some(last) = self.chosen.pop() {
            self.keys.insert_str(0, &last.keys);
        }
    }

    fn turn(&mut self, forward: bool) {
        let page = self.options.page.max(1);
        let start = self.highlighted / page * page;
        if !forward {
            self.highlighted = start.saturating_sub(page);
        } else if start.saturating_add(page) < self.candidates().len() {
            self.highlighted = start + page;
        }
    }

    fn update(&mut self, around: Surrounding<'_>, converter: &mut Converter) {
        self.highlighted = 0;
        let mut context = match around {
            Surrounding::Unknown => end_of(self.line.before(), RECENT).to_string(),
            _ => self.before(around).to_string(),
        };
        self.chosen.iter().for_each(|c| context.push_str(&c.text));
        // One line is context. Other lines are often unrelated output in a terminal.
        let line = context.rsplit('\n').next().unwrap_or("");
        self.conversion = converter
            .convert_for(&self.keys, line, self.options, &|| false, self.transient)
            .unwrap_or_default();
    }

    fn punctuation(&mut self, c: char, around: Surrounding<'_>) -> Option<String> {
        if !self.style.punctuation || around == Surrounding::Private {
            return None;
        }
        let before = self.before(around).chars().last();
        // 3.14, main.rs, a:b, f(x)
        if before.is_some_and(|b| b.is_ascii_alphanumeric()) && ".:,()[]'\"-_/".contains(c) {
            return None;
        }
        let mark = match c {
            ',' => "，",
            '.' => "。",
            '?' => "？",
            '!' => "！",
            ';' => "；",
            ':' => "：",
            '\\' => "、",
            '(' => "（",
            ')' => "）",
            '<' => "《",
            '>' => "》",
            '^' => "……",
            '"' | '\'' => {
                let double = c == '"';
                let open = &mut self.quote_open[usize::from(double)];
                *open = !*open;
                match (double, *open) {
                    (true, true) => "“",
                    (true, false) => "”",
                    (false, true) => "‘",
                    (false, false) => "’",
                }
            }
            _ => return None,
        };
        Some(mark.into())
    }
}

fn learn(converter: &mut Converter, keys: &str, text: &str, splits: &[u8]) {
    let before = converter.memory.len();
    if converter.memory.learn(keys, text, splits) {
        if converter.memory.len() < before {
            // An eviction may have removed some Latin entries.
            converter.refresh_learned();
        } else if latin::acceptable(text) {
            converter.latin.add_learned(text);
        }
    }
}

fn chinese(c: char) -> bool {
    matches!(c, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

#[cfg(test)]
impl Session {
    pub fn recent_for_tests(&self) -> &str {
        self.line.before()
    }
}
