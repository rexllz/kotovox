//! Sound sources. The microphone is open only while the user holds the key.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Samples per second that the speech model expects.
pub const RATE: u32 = kotovox_speech::features::RATE as u32;

pub trait Source {
    /// Append only new samples at [`RATE`], flushing the last fraction on stop.
    fn append(&mut self, samples: &mut Vec<f32>, finished: bool) -> Result<(), String>;
}

struct Shared {
    /// Mono samples at the rate of the device.
    raw: Vec<f32>,
    error: Option<String>,
}

pub struct Microphone {
    shared: Arc<Mutex<Shared>>,
    pending: Vec<f32>,
    rate: u32,
    _stream: cpal::Stream,
}

impl Microphone {
    pub fn open(clock: Arc<crate::meter::Clock>) -> Result<Self, String> {
        let device = cpal::default_host().default_input_device().ok_or("no microphone")?;
        let config = device.default_input_config().map_err(|e| format!("microphone: {e}"))?;
        let shared = Arc::new(Mutex::new(Shared { raw: Vec::new(), error: None }));
        let (channels, rate) = (usize::from(config.channels()).max(1), config.sample_rate());
        macro_rules! open {
            ($sample:ty, $scale:expr) => {{
                let (sink, errors) = (shared.clone(), shared.clone());
                device.build_input_stream(
                    config.config(),
                    move |data: &[$sample], _: &cpal::InputCallbackInfo| {
                        if !data.is_empty() {
                            clock.received();
                        }
                        if let Ok(mut s) = sink.lock() {
                            s.raw.extend(data.chunks_exact(channels).map(|frame| {
                                frame.iter().map(|&v| v as f32 * $scale).sum::<f32>() / channels as f32
                            }));
                        }
                    },
                    move |e| {
                        if let Ok(mut s) = errors.lock() {
                            s.error = Some(format!("microphone: {e}"));
                        }
                    },
                    None,
                )
            }};
        }
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => open!(f32, 1.0),
            cpal::SampleFormat::I16 => open!(i16, 1.0 / 32768.0),
            cpal::SampleFormat::I32 => open!(i32, 1.0 / 2_147_483_648.0),
            other => return Err(format!("microphone: unsupported sample format {other}")),
        }
        .map_err(|e| format!("microphone: {e}"))?;
        stream.play().map_err(|e| format!("microphone: {e}"))?;
        Ok(Self { shared, pending: Vec::new(), rate, _stream: stream })
    }
}

impl Source for Microphone {
    fn append(&mut self, samples: &mut Vec<f32>, finished: bool) -> Result<(), String> {
        {
            let mut shared = self.shared.lock().map_err(|_| "microphone: stopped")?;
            if let Some(e) = shared.error.take() {
                return Err(e);
            }
            self.pending.append(&mut shared.raw);
        }
        // Leave the callback free to collect sound during resampling.
        append_resampled(&mut self.pending, self.rate, samples, finished);
        Ok(())
    }
}

fn append_resampled(pending: &mut Vec<f32>, rate: u32, samples: &mut Vec<f32>, finished: bool) {
    // Only cut at a common sample boundary. Rounding each preview independently
    // would drop samples at fractional ratios such as 44.1 kHz to 16 kHz.
    let (mut a, mut b) = (rate, RATE);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let period = (rate / a) as usize;
    let n = if finished {
        pending.len()
    } else {
        // Interpolation needs the next source sample at an upsampling boundary.
        let available = pending.len().saturating_sub(usize::from(rate < RATE));
        available / period * period
    };
    resample_into(&pending[..n], rate, pending.get(n).copied(), samples);
    pending.drain(..n);
}

/// Plays a file as if it were spoken now, for tests without a microphone.
pub struct Playback {
    all: Vec<f32>,
    start: Instant,
    sent: usize,
}

impl Playback {
    pub fn open(path: &Path) -> Result<Self, String> {
        Ok(Self { all: read_wav(path)?, start: Instant::now(), sent: 0 })
    }
}

impl Source for Playback {
    fn append(&mut self, samples: &mut Vec<f32>, _: bool) -> Result<(), String> {
        let now = (self.start.elapsed().as_secs_f32() * RATE as f32) as usize;
        let end = now.min(self.all.len());
        samples.extend_from_slice(&self.all[self.sent..end]);
        self.sent = end;
        Ok(())
    }
}

/// Averages when going down and interpolates when going up. Enough for speech.
fn resample(input: &[f32], rate: u32) -> Vec<f32> {
    let mut out = Vec::new();
    resample_into(input, rate, None, &mut out);
    out
}

fn resample_into(input: &[f32], rate: u32, next: Option<f32>, out: &mut Vec<f32>) {
    if rate == RATE || input.is_empty() {
        out.extend_from_slice(input);
        return;
    }
    let count = (input.len() as u64 * u64::from(RATE) / u64::from(rate)) as usize;
    let at = |i: usize| input.get(i).copied().or(next).unwrap_or(input[input.len() - 1]);
    out.extend((0..count).map(|i| {
        let position = i as u64 * u64::from(rate);
        let from = (position / u64::from(RATE)) as usize;
        if rate > RATE {
            let to = ((position + u64::from(rate)) / u64::from(RATE)) as usize;
            input[from..to].iter().sum::<f32>() / (to - from) as f32
        } else {
            let part = (position % u64::from(RATE)) as f32 / RATE as f32;
            at(from) * (1.0 - part) + at(from + 1) * part
        }
    }));
}

/// Reads WAV files with 16-bit integer or 32-bit float samples.
pub fn read_wav(path: &Path) -> Result<Vec<f32>, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let parse = || {
        if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
            return None;
        }
        let (mut at, mut format) = (12, None);
        loop {
            let size = u32::from_le_bytes(data.get(at + 4..at + 8)?.try_into().ok()?) as usize;
            let body = data.get(at + 8..(at + 8).checked_add(size)?)?;
            match &data[at..at + 4] {
                b"fmt " => {
                    let short = |i: usize| Some(u16::from_le_bytes([*body.get(i)?, *body.get(i + 1)?]));
                    let rate = u32::from_le_bytes(body.get(4..8)?.try_into().ok()?);
                    if rate < 4_000 || short(2)? == 0 {
                        return None;
                    }
                    let bytes = match (short(0)?, short(14)?) {
                        (1 | 0xfffe, 16) => 2,
                        (3, 32) => 4,
                        _ => return None,
                    };
                    format = Some((bytes, usize::from(short(2)?), rate));
                }
                b"data" => {
                    let (bytes, channels, rate) = format?;
                    if !body.len().is_multiple_of(bytes * channels) {
                        return None;
                    }
                    let channel = |f: &[u8]| match bytes {
                        2 => f32::from(i16::from_le_bytes([f[0], f[1]])) / 32768.0,
                        _ => f32::from_le_bytes([f[0], f[1], f[2], f[3]]),
                    };
                    let mono: Vec<f32> = body
                        .chunks_exact(bytes * channels)
                        .map(|frame| frame.chunks_exact(bytes).map(channel).sum::<f32>() / channels as f32)
                        .collect();
                    if mono.iter().any(|v| !v.is_finite()) {
                        return None;
                    }
                    return Some(resample(&mono, rate));
                }
                _ => {}
            }
            at += 8 + size + size % 2;
        }
    };
    parse().ok_or_else(|| format!("{}: not a WAV file with 16-bit or float samples", path.display()))
}

pub const TAIL: Duration = Duration::from_millis(120);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_length_and_level() {
        for rate in [8_000, 16_000, 44_100, 48_000] {
            let out = resample(&vec![0.5; rate as usize], rate);
            assert!(out.len().abs_diff(RATE as usize) <= 1, "{rate}: {}", out.len());
            assert!(out.iter().all(|v| (v - 0.5).abs() < 1e-5));
        }
        assert!(resample(&[], 48_000).is_empty());
    }

    #[test]
    fn incremental_resampling_matches_one_pass_at_arbitrary_boundaries() {
        for rate in [8_000, 11_025, 16_000, 44_100, 48_000, 96_000] {
            let input: Vec<_> = (0..30_007).map(|i| (i as f32 * 0.001).sin()).collect();
            let mut pending = Vec::new();
            let mut output = Vec::new();
            for chunk in input.chunks(313) {
                pending.extend_from_slice(chunk);
                append_resampled(&mut pending, rate, &mut output, false);
                assert!(pending.len() <= 441);
            }
            append_resampled(&mut pending, rate, &mut output, true);
            assert!(pending.is_empty());
            assert_eq!(output, resample(&input, rate));
        }
    }

    #[test]
    fn reads_wav_files_and_rejects_others() {
        let wav = |format: u16, bits: u16, body: &[u8]| {
            let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
            w.extend([format.to_le_bytes(), 2u16.to_le_bytes()].concat());
            w.extend([RATE.to_le_bytes(), 0u32.to_le_bytes()].concat());
            w.extend([4u16.to_le_bytes(), bits.to_le_bytes()].concat());
            w.extend([&b"data"[..], &(body.len() as u32).to_le_bytes(), body].concat());
            w
        };
        let home = crate::support::Home::new();
        let path = home.0.join("fixture.wav");
        let read = |data: Vec<u8>| {
            std::fs::write(&path, data).unwrap();
            read_wav(&path)
        };
        assert_eq!(read(wav(1, 16, &[0, 0x40, 0, 0, 0, 0, 0, 0xc0])).unwrap(), [0.25, -0.25]);
        assert_eq!(read(wav(3, 32, &[0.25f32.to_le_bytes(), [0; 4]].concat())).unwrap(), [0.125]);
        assert!(read(wav(3, 32, &[f32::NAN.to_le_bytes(), [0; 4]].concat())).is_err());
        let mut zero = wav(1, 16, &[0; 4]);
        zero[24..28].fill(0);
        assert!(read(zero).is_err());
        let mut truncated = wav(1, 16, &[0; 4]);
        truncated.pop();
        assert!(read(truncated).is_err());
        assert!(read(wav(1, 24, &[0; 12])).is_err() && read(b"RIFF".to_vec()).is_err());
    }
}
