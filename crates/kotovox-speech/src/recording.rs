//! Speech of any length, while it goes on.
//!
//! What was said a while ago is settled, sentence by sentence, and the rest is heard again
//! whenever there is more. So every word is understood together with what follows it, and the
//! work for a preview does not grow with the length of the speech.

use crate::decode::Heard;
use crate::features::RATE;
use crate::names::Names;
use crate::pronunciation::{Personal, Template, Trace};
use crate::{Ears, Error};
use kotovox_core::dictation::WholeWord;

/// Longer speech is settled up to the end of a sentence.
const OPEN: usize = 12 * RATE;
/// Speech without such an end is settled at a shorter pause when it gets as long as this. The
/// speech model cannot listen to more than 40 seconds at once.
const MOST: usize = 24 * RATE;
/// What follows for so long shows whether a sentence was really over.
const AHEAD: usize = 4 * RATE;
/// The model writes a word when it has heard it. The word is over at most this long before.
const LATE: usize = RATE * 35 / 100;
/// The next word has begun at least this long before it is written.
const EARLY: usize = RATE / 10;
/// Samples whose loudness is measured together: enough for one swing of a low voice.
const FRAME: usize = RATE / 50;
/// Samples that show how quiet a pause is.
const PAUSE: usize = 5 * FRAME;
/// Digital silence is not always zero: the last of 16 bits may flicker. Anything louder than that
/// can be a soft voice and a microphone that is turned down.
const NOTHING: f32 = 1e-9;
/// How loud the loudest moment has to be. In quieter speech, the finer details fall below the limit
/// that the speech model was trained with. Making it even louder does not help any more, and noise
/// begins to sound like words.
const CLEAR: f32 = 1e-5;

/// One recording.
pub struct Recording {
    /// Text before the cursor.
    before: String,
    names: Names,
    /// One field-local preference for the entire final transcript. Never
    /// apply it to a recognition window or a provisional prefix.
    pub whole: Option<WholeWord>,
    trace: Option<Trace>,
    settled: String,
    /// Where the open part begins.
    from: usize,
    /// The text of the open part, and where it ended when that was heard.
    open: String,
    heard: usize,
    /// The quietest and the loudest moment that was heard.
    range: (f32, f32),
}

impl Recording {
    /// Starts after the text before the cursor.
    pub fn new(before: String, names: Names) -> Self {
        let (settled, open) = (String::new(), String::new());
        Self {
            before,
            names,
            whole: None,
            trace: None,
            settled,
            from: 0,
            open,
            heard: 0,
            range: (f32::INFINITY, 0.0),
        }
    }

    /// Enable pronunciation matching and temporarily keep the token alignment for later corrections.
    pub fn personalize(&mut self, lookup: impl FnMut(&str, &str) -> Option<Template>) {
        self.names.personal = Some(Box::new(Personal::new(self.names.list(), lookup)));
        self.trace = Some(Trace::default());
    }

    /// Only learn from text which was actually submitted without a subsequent rewrite.
    pub fn take_trace(&mut self, submitted: &str) -> Option<Trace> {
        let trace = self.trace.take()?;
        if submitted.strip_prefix(&self.settled) != Some(self.open.as_str()) {
            return None;
        }
        trace.finish(submitted)
    }

    /// The text of all samples so far. They are only heard again if somebody went on speaking.
    pub fn text(&mut self, samples: &[f32], ears: &mut dyn Ears) -> Result<String, Error> {
        Ok(self.preview(samples, ears, &|| false)?.unwrap_or_default())
    }

    /// An interrupted preview consumes no samples. The next call gets the same
    /// audio plus everything the microphone delivered during recognition.
    pub fn preview(
        &mut self,
        samples: &[f32],
        ears: &mut dyn Ears,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<String>, Error> {
        let new = &samples[self.heard..];
        let range = self.range_with(new);
        // What was heard last can be half a word, which is only written once the rest is there.
        let unsure = &samples[self.heard.saturating_sub(LATE)..];
        if !new.is_empty() && audible(unsure, range) {
            // If several windows must be settled, finish the transaction.
            let interruptible = samples.len() - self.from <= MOST;
            // All parts get the same, so that the pauses stay as quiet as they are.
            let gain = (CLEAR / range.1.max(NOTHING)).sqrt();
            loop {
                let sound = &samples[self.from..samples.len().min(self.from + MOST)];
                let last = self.from + sound.len() == samples.len();
                // Silence makes speech models invent words.
                if let Some(p) = self.names.personal.as_mut() {
                    p.discard();
                }
                let heard = if audible(sound, range) {
                    let before = [self.before.as_str(), &self.settled].concat();
                    let louder: Vec<f32>;
                    let sound = if gain > 1.0 {
                        louder = sound.iter().map(|v| v * gain).collect();
                        &louder
                    } else {
                        sound
                    };
                    if interruptible {
                        let Some(result) = ears.hear_until(sound, &before, &mut self.names, stop)? else {
                            return Ok(None);
                        };
                        result
                    } else {
                        ears.hear(sound, &before, &mut self.names)?
                    }
                } else {
                    Heard::default()
                };
                if let (Some(trace), Some(p)) = (&mut self.trace, &mut self.names.personal) {
                    trace.replace(self.settled.len(), &heard, p);
                }
                let place = if sound.len() > OPEN { cut(&heard, sound, last) } else { None };
                let (text, time) = place.unwrap_or((0, 0));
                self.settled += &heard.text[..text];
                self.open = heard.text[text..].into();
                self.from += time;
                if last {
                    break;
                }
            }
            self.heard = samples.len();
        }
        self.range = range;
        Ok(Some([self.settled.as_str(), &self.open].concat()))
    }

    fn range_with(&self, new: &[f32]) -> (f32, f32) {
        let (mut quiet, mut loud) = self.range;
        for moment in new.chunks_exact(PAUSE).map(loudness) {
            // A pause matters for soft speech. Ignore silence before the microphone opened.
            if loud > NOTHING {
                quiet = quiet.min(moment);
            }
            loud = loud.max(moment);
        }
        (quiet, loud)
    }

    /// Release can only reuse a preview after the same late-word window
    /// that would allow the decoder to skip a new pass. Otherwise an
    /// in-flight syllable after a short pause could arrive after commit.
    pub fn is_over(&self, samples: &[f32]) -> bool {
        let range = self.range_with(&samples[self.heard..]);
        !audible(&samples[samples.len().saturating_sub(LATE)..], range)
    }

    /// Drops samples that are not needed any more. The rest is what [`text`](Self::text) expects
    /// next time, with more at the end.
    pub fn release(&mut self, samples: &mut Vec<f32>) {
        samples.drain(..self.from);
        self.heard -= self.from;
        self.from = 0;
    }
}

fn audible(samples: &[f32], (quietest, loudest): (f32, f32)) -> bool {
    let limit = (4.0 * quietest).min(loudest / 30.0).max(NOTHING);
    samples.chunks(FRAME).any(|c| loudness(c) > limit)
}

/// Where to settle: a position in the text, and one in the sound. If this is the last part of the
/// speech so far, it can also wait for a better place.
fn cut(heard: &Heard, sound: &[f32], last: bool) -> Option<(usize, usize)> {
    let latest = sound.len() - AHEAD;
    let mut best: Option<((u8, usize), usize, usize, usize)> = None;
    let mut spoken = 0;
    for (i, &(start, at)) in heard.pieces.iter().enumerate().take_while(|(_, p)| p.1 <= latest) {
        let (text, next) =
            heard.pieces.get(i + 1).copied().unwrap_or((heard.text.len(), sound.len() + EARLY));
        if start == text {
            // Left out, like a hesitation. It belongs to what follows.
            continue;
        }
        let (before, after) = heard.text.split_at(text);
        let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
        let (end, follows) = (before.chars().next_back(), after.chars().next());
        // The end of a sentence is best, then a comma. Without either, the longest gap has to do.
        let place = match end {
            Some('。' | '？' | '！' | '.' | '?' | '!') => Some((2, at)),
            Some('，' | '、' | '；' | '：' | ',' | ';' | ':') => Some((1, at)),
            _ => {
                spoken = at;
                // Not inside a word, and not before the mark that belongs to it.
                let mark = follows.is_some_and(|c| c != ' ' && !c.is_alphanumeric());
                (!mark && !(word(end) && word(follows))).then_some((0, next - at))
            }
        };
        if let Some(place) = place
            && best.is_none_or(|(b, ..)| place > b)
        {
            best = Some((place, text, spoken, next));
        }
    }
    let pause =
        |spoken: usize, next: usize| quietest(sound, spoken.saturating_sub(LATE), next.saturating_sub(EARLY));
    match best {
        Some(((2, _), text, spoken, next)) => Some((text, pause(spoken, next))),
        _ if last && sound.len() < MOST => None,
        Some((_, text, spoken, next)) => Some((text, pause(spoken, next))),
        // One endless word, or nothing at all. What was written is kept in any case.
        None => match heard.pieces.iter().position(|p| p.1 > latest) {
            Some(0) => Some((0, (heard.pieces[0].1 - RATE).min(latest))),
            Some(i) => Some((heard.pieces[i].0, pause(heard.pieces[i - 1].1, heard.pieces[i].1))),
            None => Some((heard.text.len(), latest)),
        },
    }
}

/// The middle of the quietest moment.
fn quietest(sound: &[f32], from: usize, to: usize) -> usize {
    // The middle counts most, so a short pause ends up there.
    const SHAPE: [f32; 10] = [1.0, 2.0, 3.0, 4.0, 5.0, 5.0, 4.0, 3.0, 2.0, 1.0];
    let frames: Vec<f32> = sound[from..to.max(from)].chunks_exact(FRAME).map(loudness).collect();
    let moments = frames.windows(SHAPE.len()).map(|w| w.iter().zip(SHAPE).map(|(l, s)| l * s).sum::<f32>());
    let best = moments.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
    best.map_or(from.midpoint(to), |(i, _)| from + (i + SHAPE.len() / 2) * FRAME).max(1)
}

/// How much the sound moves. Some microphones add a constant offset, which nobody can hear.
fn loudness(samples: &[f32]) -> f32 {
    let mean = |values: &mut dyn Iterator<Item = f32>| values.sum::<f32>() / samples.len() as f32;
    let middle = mean(&mut samples.iter().copied());
    mean(&mut samples.iter().map(|v| (v - middle) * (v - middle)))
}

/// Whether nobody has said anything yet.
pub fn is_silent(samples: &[f32]) -> bool {
    samples.chunks(FRAME).filter(|c| loudness(c) > NOTHING).nth(4).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: &str = "天地玄黄宇宙洪荒日月盈昃辰宿列张寒来暑往秋收冬藏";

    /// Every word is spoken with a loudness of its own. A pause after it becomes a comma, a longer
    /// one ends the sentence, and so does the end of the sound.
    #[derive(Default)]
    struct Script {
        heard: usize,
        longest: usize,
        before: String,
    }

    impl Ears for Script {
        fn hear(&mut self, samples: &[f32], before: &str, _: &mut Names) -> Result<Heard, Error> {
            self.heard += 1;
            self.longest = self.longest.max(samples.len());
            self.before = before.into();
            let mut all = Heard::default();
            let mut at = 0;
            while at < samples.len() {
                let level = samples[at].abs();
                let size = samples[at..].iter().take_while(|v| v.abs() == level).count();
                let quiet = level < 0.05;
                if !quiet {
                    all.pieces.push((all.text.len(), at + size));
                    all.text.push(WORDS.chars().nth((level * 100.0).round() as usize - 10).unwrap());
                }
                let mark = if at + size == samples.len() || quiet && size > RATE / 2 {
                    "。"
                } else if quiet && size > RATE / 4 {
                    "，"
                } else {
                    ""
                };
                if !mark.is_empty() && !all.text.is_empty() {
                    all.pieces.push((all.text.len(), at + size.min(RATE / 2)));
                    all.text += mark;
                }
                at += size;
            }
            Ok(all)
        }
    }

    /// Words of a third of a second. The numbers say how many belong together, and how long the
    /// pause after them is, in milliseconds.
    fn speech(parts: &[(usize, usize)]) -> Vec<f32> {
        let mut samples = Vec::new();
        let mut word = 0;
        for &(words, pause) in parts {
            for _ in 0..words {
                let level = 0.1 + 0.01 * (word % 24) as f32;
                samples.extend((0..RATE / 3).map(|i| if i % 2 == 0 { level } else { -level }));
                samples.resize(samples.len() + RATE / 20, 0.0);
                word += 1;
            }
            samples.resize(samples.len() + pause * RATE / 1000, 0.0);
        }
        samples
    }

    fn live(samples: &[f32], ears: &mut Script) -> String {
        let mut recording = Recording::new("前文".into(), Names::default());
        let mut text = String::new();
        let mut now = Vec::new();
        for more in samples.chunks(RATE * 2 / 5) {
            now.extend(more);
            text = recording.text(&now, ears).unwrap();
            recording.release(&mut now);
        }
        text
    }

    #[test]
    fn an_interrupted_preview_does_not_consume_any_of_the_final_audio() {
        let mut recording = Recording::new("前文".into(), Names::default());
        let mut ears = Script::default();
        let mut samples = speech(&[(15, 600), (16, 600), (15, 0)]);
        recording.text(&samples, &mut ears).unwrap();
        recording.release(&mut samples);
        samples.extend(speech(&[(4, 0)]));
        let saved = (
            recording.heard,
            recording.range,
            recording.from,
            recording.settled.clone(),
            recording.open.clone(),
        );
        assert!(recording.preview(&samples, &mut ears, &|| true).unwrap().is_none());
        assert_eq!(
            (
                recording.heard,
                recording.range,
                recording.from,
                recording.settled.clone(),
                recording.open.clone()
            ),
            saved
        );
        let previous = recording.settled.clone();
        samples.extend(speech(&[(1, 0)]));
        let last = Script::default().hear(&samples, "", &mut Names::default()).unwrap();
        assert_eq!(recording.text(&samples, &mut ears).unwrap(), previous + &last.text);
    }

    #[test]
    fn long_speech_reads_as_if_it_was_heard_at_once() {
        let all = |samples: &[f32]| Script::default().hear(samples, "", &mut Names::default()).unwrap().text;
        let sentences = speech(&[(9, 300), (7, 700)].repeat(12));
        let commas = speech(&[(9, 300)].repeat(20));
        for samples in [&sentences, &commas] {
            let mut ears = Script::default();
            assert_eq!(live(samples, &mut ears), all(samples));
            assert!(ears.before.starts_with("前文天地") && ears.longest <= MOST + RATE / 2);
            let mut once = Recording::new(String::new(), Names::default());
            assert_eq!(once.text(samples, &mut Script::default()).unwrap(), all(samples));
        }
        // Nobody can speak like this, but no word may be lost.
        let endless = speech(&[(200, 0)]);
        assert_eq!(live(&endless, &mut Script::default()).replace('。', ""), all(&endless).replace('。', ""));
    }

    /// Only measures how far the sound moves from its middle.
    #[derive(Default)]
    struct Meter(Vec<f32>);

    impl Ears for Meter {
        fn hear(&mut self, samples: &[f32], _: &str, _: &mut Names) -> Result<Heard, Error> {
            let (low, high) = samples.iter().fold((f32::MAX, f32::MIN), |(l, h), v| (v.min(l), v.max(h)));
            self.0.push((high - low) / 2.0);
            Ok(Heard { text: "好".into(), pieces: vec![(0, RATE)] })
        }
    }

    #[test]
    fn faint_speech_is_heard_and_made_louder() {
        let normal = speech(&[(3, 300), (2, 0)]);
        for (volume, offset) in [(1.0, 0.0), (0.1, 0.0), (1e-3, 0.0), (5e-4, 0.0), (1e-3, 0.02), (1e-6, 0.02)]
        {
            let samples: Vec<f32> = normal.iter().map(|v| v * volume + offset).collect();
            let mut meter = Meter::default();
            let mut recording = Recording::new(String::new(), Names::default());
            let half = samples.len() / 2;
            recording.text(&samples[..half], &mut meter).unwrap();
            recording.text(&samples, &mut meter).unwrap();
            let heard = if volume > 1e-5 { 2 } else { 0 };
            assert_eq!((meter.0.len(), is_silent(&samples)), (heard, heard == 0), "{volume} {offset}");
            // What is loud enough stays as it is.
            let expected = if volume < 0.1 { 0.003..0.006 } else { 0.1 * volume..0.15 * volume };
            assert!(meter.0.iter().all(|l| expected.contains(l)), "{volume} {offset}: {:?}", meter.0);
        }
    }

    fn tone(level: f32, tenths: usize) -> Vec<f32> {
        [level, -level].repeat(tenths * RATE / 20)
    }

    #[test]
    fn a_soft_word_after_a_pause_is_heard() {
        let mut ears = Script::default();
        let mut recording = Recording::new(String::new(), Names::default());
        let mut samples = speech(&[(5, 0)]);
        // Every word is heard once more when it is over.
        let parts = [(1e-4, 0, 1), (1e-4, 4, 2), (1e-4, 20, 2), (0.015, 2, 3), (1e-4, 4, 4), (1e-4, 20, 4)];
        for (level, tenths, heard) in parts {
            samples.extend(tone(level, tenths));
            recording.text(&samples, &mut ears).unwrap();
            assert_eq!(ears.heard, heard, "{level} for {tenths}");
        }
    }

    #[test]
    fn half_a_word_is_heard_again_even_if_silence_follows() {
        let mut ears = Script::default();
        let mut recording = Recording::new(String::new(), Names::default());
        let mut samples = speech(&[(3, 300), (2, 0)]);
        // The last word began a moment ago.
        samples.truncate(samples.len() - RATE / 4);
        for (more, heard) in [(0, 1), (0, 1), (RATE * 2 / 5, 2), (RATE * 2 / 5, 2), (RATE * 60, 2)] {
            samples.resize(samples.len() + more, 0.0);
            recording.text(&samples, &mut ears).unwrap();
            assert_eq!(ears.heard, heard, "{more} more");
        }
    }

    #[test]
    fn a_soft_voice_after_a_loud_noise_is_heard() {
        let mut meter = Meter::default();
        let mut recording = Recording::new(String::new(), Names::default());
        // Somebody knocks against the microphone, which has a little noise of its own.
        let mut samples = [tone(0.5, 2), tone(5e-5, 10)].concat();
        recording.text(&samples, &mut meter).unwrap();
        samples.extend(tone(1.5e-3, 3));
        recording.text(&samples, &mut meter).unwrap();
        assert_eq!((meter.0.len(), recording.is_over(&samples)), (2, false));
    }

    #[test]
    fn silence_is_not_heard() {
        let mut ears = Script::default();
        let mut recording = Recording::new(String::new(), Names::default());
        let mut samples = vec![0.0; RATE];
        samples.extend(speech(&[(3, 0)]));
        assert_eq!(recording.text(&samples, &mut ears).unwrap(), "天地玄。");
        for _ in 0..3 {
            samples.resize(samples.len() + 60 * RATE, 0.0);
            assert_eq!(recording.text(&samples, &mut ears).unwrap(), "天地玄。");
            assert_eq!(ears.heard, 2);
        }
        samples.extend(speech(&[(2, 0)]));
        assert_eq!(recording.text(&samples, &mut ears).unwrap(), "天地玄。天地。");
        // Even if nothing ends in time, no word is lost.
        let mut heard = Heard { text: "word".into(), pieces: vec![(0, RATE), (2, 21 * RATE)] };
        let sound = vec![0.0; MOST];
        assert_eq!(cut(&heard, &sound, false).map(|c| c.0), Some(2));
        heard.pieces.truncate(1);
        assert_eq!(cut(&heard, &sound, false).map(|c| c.0), Some(4));
        heard.pieces[0].1 = 22 * RATE;
        assert_eq!(cut(&heard, &sound, false), Some((0, MOST - AHEAD)));
        // The first words can come at once, and only one pause follows for a long time.
        let hasty =
            Heard { text: "啊，好。".into(), pieces: vec![(0, 0), (3, 640), (6, 1280), (9, MOST)] };
        assert_eq!(cut(&hasty, &sound, false).map(|c| c.0), Some(6));
        assert!(is_silent(&[0.0; 16000]) && is_silent(&[]) && !is_silent(&samples));
    }
}
