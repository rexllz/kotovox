//! What the speech model sees of the sound: the energy in 80 bands of pitch, every 10 ms.
//!
//! The numbers must match the Kaldi recipe the model was trained with, so the constants here are
//! not a matter of taste.

use std::f32::consts::PI;

/// Bands per frame.
pub const BANDS: usize = 80;
/// Samples per second.
pub const RATE: usize = 16_000;
const WINDOW: usize = RATE / 40;
const SHIFT: usize = RATE / 100;
/// The window rounded up to a power of two.
const SIZE: usize = 512;
const LOWEST: f32 = 20.0;
const HIGHEST: f32 = RATE as f32 / 2.0 - 400.0;

/// Tables shared by all frames.
pub struct Features {
    // Hann weight and bit-reversed destination of each real sample.
    window: Vec<(f32, usize)>,
    /// For each band, its first frequency bin and the weights from there.
    bands: Vec<(usize, Vec<f32>)>,
    turns: Vec<(f32, f32)>,
}

impl Default for Features {
    fn default() -> Self {
        let hann = |i: usize| 0.5 - 0.5 * (2.0 * PI * i as f32 / (WINDOW - 1) as f32).cos();
        let mel = |hertz: f32| 1127.0 * (1.0 + hertz / 700.0).ln();
        let step = (mel(HIGHEST) - mel(LOWEST)) / (BANDS + 1) as f32;
        let band = |b: usize| {
            let (left, center) = (mel(LOWEST) + b as f32 * step, mel(LOWEST) + (b + 1) as f32 * step);
            let right = center + step;
            let bins = (0..SIZE / 2).map(|i| (i, mel(RATE as f32 / SIZE as f32 * i as f32)));
            let inside: Vec<_> = bins.filter(|&(_, m)| m > left && m < right).collect();
            let weight = |m: f32| {
                if m <= center { (m - left) / (center - left) } else { (right - m) / (right - center) }
            };
            (inside.first().map_or(0, |b| b.0), inside.iter().map(|b| weight(b.1)).collect())
        };
        let turn = |i: usize| {
            let (sin, cos) = (-2.0 * PI * i as f32 / SIZE as f32).sin_cos();
            (cos, sin)
        };
        Self {
            window: (0..WINDOW)
                .map(|i| (hann(i).powf(0.85), i.reverse_bits() >> (usize::BITS - SIZE.trailing_zeros())))
                .collect(),
            bands: (0..BANDS).map(band).collect(),
            // Each stage uses 1, 2, 4, ... roots in sequence. Store them in
            // that order so each butterfly loop can read a contiguous slice.
            turns: (0..SIZE.trailing_zeros())
                .flat_map(|stage| (0..SIZE / 2).step_by((SIZE / 2) >> stage).map(turn))
                .collect(),
        }
    }
}

impl Features {
    /// One row of [`BANDS`] log energies for every 10 ms of 16 kHz sound.
    pub fn compute(&self, samples: &[f32]) -> Vec<f32> {
        let frames = (samples.len() + SHIFT / 2) / SHIFT;
        let mut out = Vec::with_capacity(frames * BANDS);
        let mut wave = [0.0f32; WINDOW];
        let mut bins = [(0.0f32, 0.0f32); SIZE];
        for frame in 0..frames {
            // The first and last windows reach over the edge, where the sound is mirrored.
            let start = (frame * SHIFT + SHIFT / 2) as isize - (WINDOW / 2) as isize;
            if start >= 0 && start as usize + WINDOW <= samples.len() {
                wave.copy_from_slice(&samples[start as usize..][..WINDOW]);
            } else {
                for (i, v) in wave.iter_mut().enumerate() {
                    *v = samples[mirror(start + i as isize, samples.len())];
                }
            }
            let mean = wave.iter().sum::<f32>() / WINDOW as f32;
            wave.iter_mut().for_each(|v| *v -= mean);
            for i in (1..WINDOW).rev() {
                wave[i] -= 0.97 * wave[i - 1];
            }
            wave[0] -= 0.97 * wave[0];
            bins.fill((0.0, 0.0));
            for (v, &(w, bin)) in wave.iter().zip(&self.window) {
                bins[bin].0 = v * w;
            }
            self.transform(&mut bins);
            for (first, weights) in &self.bands {
                let energy = bins[*first..].iter().zip(weights).map(|((r, i), w)| w * (r * r + i * i));
                out.push(energy.sum::<f32>().max(f32::EPSILON).ln());
            }
        }
        out
    }

    /// In-place Fourier transform of an already bit-reversed input.
    fn transform(&self, bins: &mut [(f32, f32); SIZE]) {
        let mut half = 1;
        while half < SIZE {
            // The previous stages used a total of half - 1 roots.
            let turns = &self.turns[half - 1..][..half];
            for block in bins.chunks_exact_mut(2 * half) {
                let (low, high) = block.split_at_mut(half);
                for ((a, b), (cos, sin)) in low.iter_mut().zip(high).zip(turns) {
                    let turned = (b.0 * cos - b.1 * sin, b.0 * sin + b.1 * cos);
                    *b = (a.0 - turned.0, a.1 - turned.1);
                    *a = (a.0 + turned.0, a.1 + turned.1);
                }
            }
            half *= 2;
        }
    }
}

fn mirror(mut at: isize, len: usize) -> usize {
    let len = len as isize;
    while at < 0 || at >= len {
        at = if at < 0 { -at - 1 } else { 2 * len - 1 - at };
    }
    at as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bit_reversed_window_matches_a_direct_fourier_transform() {
        let features = Features::default();
        let mut bins = [(0., 0.); SIZE];
        // Unevenly spaced impulses expose a reversed phase or a skipped stage.
        let impulses = [(3, 0.25), (31, -0.75), (89, 0.5), (257, 0.125), (398, -0.375)];
        for (i, value) in impulses {
            let (weight, bin) = features.window[i];
            bins[bin].0 = value * weight;
        }
        features.transform(&mut bins);
        for (k, (re, im)) in bins.iter().enumerate() {
            let (mut real, mut imaginary) = (0., 0.);
            for (i, value) in impulses {
                let phase = -std::f64::consts::TAU * (k * i) as f64 / SIZE as f64;
                let scaled = f64::from(value * features.window[i].0);
                real += scaled * phase.cos();
                imaginary += scaled * phase.sin();
            }
            assert!((f64::from(*re) - real).abs() < 1e-6, "real part at {k}");
            assert!((f64::from(*im) - imaginary).abs() < 1e-6, "imaginary part at {k}");
        }
    }

    #[test]
    fn a_tone_lights_up_its_own_band() {
        let features = Features::default();
        for hertz in [300.0, 1000.0, 4000.0f32] {
            let tone: Vec<f32> =
                (0..RATE).map(|i| (2.0 * PI * hertz * i as f32 / RATE as f32).sin() * 0.5).collect();
            let all = features.compute(&tone);
            assert_eq!(all.len(), 100 * BANDS);
            let row = &all[50 * BANDS..51 * BANDS];
            let loudest = (0..BANDS).max_by(|&a, &b| row[a].total_cmp(&row[b])).unwrap();
            let mel = |hertz: f32| 1127.0 * (1.0 + hertz / 700.0).ln();
            let step = (mel(HIGHEST) - mel(LOWEST)) / (BANDS + 1) as f32;
            let expected = (mel(hertz) - mel(LOWEST)) / step - 1.0;
            assert!((loudest as f32 - expected).abs() <= 1.0, "{hertz}: band {loudest}, not {expected}");
        }
    }

    #[test]
    fn very_short_sound_is_mirrored_not_read_out_of_bounds() {
        let features = Features::default();
        assert!(features.compute(&[]).is_empty());
        assert_eq!(features.compute(&[0.1; 90]).len(), BANDS);
        assert_eq!((mirror(-1, 3), mirror(3, 3), mirror(-4, 3), mirror(7, 3)), (0, 2, 2, 1));
    }
}
