//! Capture times use the helper's monotonic clock. Never infer a keypress time
//! from file timestamps or mistake decoder progress for microphone activity.
use crate::RATE;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub struct Clock {
    start: Instant,
    first: OnceLock<Duration>,
    stop: OnceLock<Duration>,
}

impl Clock {
    pub fn new() -> Self {
        Self { start: Instant::now(), first: OnceLock::new(), stop: OnceLock::new() }
    }

    /// Called on the first non-empty device buffer, even if every frame is zero.
    pub fn received(&self) {
        self.first.get_or_init(|| self.start.elapsed());
    }

    pub fn released(&self) {
        let _ = self.stop.set(self.start.elapsed());
    }

    pub fn is_released(&self) -> bool {
        self.stop.get().is_some()
    }

    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    fn summary(&self, frames: usize, first_signal: Option<usize>) -> String {
        let ms = |d: &Duration| d.as_millis();
        let audio_ms = |n: usize| n as u64 * 1000 / u64::from(RATE);
        serde_json::json!({
            "start_to_first_buffer_ms":self.first.get().map(ms),
            "start_to_stop_ms":self.stop.get().map(ms),
            "stop_to_result_ms":self.stop.get().map(|stop| self.start.elapsed().saturating_sub(*stop).as_millis()),
            "audio_ms":audio_ms(frames),
            "first_signal_offset_ms":first_signal.map(audio_ms),
        })
        .to_string()
    }
}

#[derive(Default)]
pub struct Meter {
    frames: usize,
    first_signal: Option<usize>,
    block_frames: usize,
    energy: f32,
    previous_signal: bool,
    last_buffer: Duration,
    last_signal: Duration,
    last_update: Option<Duration>,
}

impl Meter {
    pub fn push(&mut self, frames: &[f32], clock: &Clock) -> Option<String> {
        self.update(frames, clock.elapsed())
    }

    // Bluetooth can deliver zeroes or an isolated click before it carries
    // sound. Require two consecutive 10 ms blocks above the noise of the
    // lowest PCM bits (about -82 dBFS). This affects only the display.
    fn measure(&mut self, frames: &[f32], now: Duration) {
        const BLOCK: usize = RATE as usize / 100;
        const POWER: f32 = 6.31e-9;
        for &sample in frames {
            self.frames += 1;
            self.block_frames += 1;
            self.energy += sample * sample;
            if self.block_frames == BLOCK {
                let signal = self.energy > POWER * BLOCK as f32;
                if signal && self.previous_signal {
                    self.first_signal.get_or_insert(self.frames - 2 * BLOCK);
                    self.last_signal = now;
                }
                self.previous_signal = signal;
                self.energy = 0.0;
                self.block_frames = 0;
            }
        }
    }

    fn update(&mut self, frames: &[f32], now: Duration) -> Option<String> {
        // Two seconds allows for a Bluetooth microphone waking up and for
        // normal gaps between words. Lack of signal never stops capture.
        const GAP: Duration = Duration::from_secs(2);
        let waiting = self.first_signal.is_none();
        if !frames.is_empty() {
            self.last_buffer = now;
            self.measure(frames, now);
        }
        if self.first_signal.is_none() && now < GAP {
            return None;
        }
        let started = waiting && self.first_signal.is_some();
        if !started && self.last_update.is_some_and(|t| now.saturating_sub(t) < Duration::from_millis(350)) {
            return None;
        }
        self.last_update = Some(now);
        let status = if now.saturating_sub(self.last_buffer) >= GAP {
            "⚠ No audio"
        } else if now.saturating_sub(self.last_signal) >= GAP {
            "⚠ Silence"
        } else {
            "●"
        };
        Some(match self.first_signal {
            Some(start) => format!("{status} {:.1}s", (self.frames - start) as f64 / f64::from(RATE)),
            None => status.to_owned(),
        })
    }

    pub fn summary(&self, clock: &Clock) -> String {
        clock.summary(self.frames, self.first_signal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_stalled_silent_and_resumed_audio() {
        let mut m = Meter::default();
        let read = |m: &mut Meter, x: &[f32], t| m.update(x, Duration::from_secs(t)).unwrap();
        assert_eq!(read(&mut m, &[], 2), "⚠ No audio");
        let second = RATE as usize;
        assert_eq!(read(&mut m, &vec![0.; second], 3), "⚠ Silence");
        assert_eq!(read(&mut m, &vec![0.01; second], 4), "● 1.0s");
        assert_eq!(read(&mut m, &[], 7), "⚠ No audio 1.0s");
        let clock = Clock::new();
        clock.received();
        clock.released();
        let value: serde_json::Value = serde_json::from_str(&m.summary(&clock)).unwrap();
        assert_eq!(value["audio_ms"], 2000);
        assert_eq!(value["first_signal_offset_ms"], 1000);
        assert!(value["start_to_stop_ms"].is_number());
        assert!(value["stop_to_result_ms"].is_number());
    }

    #[test]
    fn startup_silence_and_a_single_click_never_start_the_counter() {
        let mut meter = Meter::default();
        let mut prefix = vec![1.0 / 32768.; RATE as usize / 2];
        prefix[123] = 0.25;
        assert_eq!(meter.update(&prefix, Duration::from_millis(500)), None);
        let faint = vec![0.0001; RATE as usize / 10];
        assert_eq!(meter.update(&faint[..201], Duration::from_millis(513)), None);
        assert_eq!(meter.update(&faint[201..], Duration::from_millis(600)).as_deref(), Some("● 0.1s"));
        assert_eq!(meter.first_signal, Some(prefix.len()));
        assert_eq!(meter.frames, prefix.len() + faint.len());
    }
}
