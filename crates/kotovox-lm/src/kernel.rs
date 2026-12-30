//! Numeric kernels. Each has a portable version that defines the result, and x86-64 versions
//! chosen once at start-up. Weights stay in the GGUF `Q8_0` layout and are never copied: a block
//! is an f16 scale followed by 32 signed bytes.

pub const BLOCK: usize = 32;
pub const BLOCK_BYTES: usize = 34;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    #[cfg(target_arch = "x86_64")]
    Avx512Vnni,
    #[cfg(target_arch = "x86_64")]
    Avx2,
    Portable,
}

impl Level {
    pub fn detect() -> Self {
        *Self::available().first().unwrap()
    }

    /// Every level this CPU can run, fastest first.
    pub fn available() -> Vec<Self> {
        let mut all = Vec::new();
        #[cfg(target_arch = "x86_64")]
        {
            let avx2 = is_x86_feature_detected!("avx2")
                && is_x86_feature_detected!("fma")
                && is_x86_feature_detected!("f16c");
            if avx2
                && is_x86_feature_detected!("avx512f")
                && is_x86_feature_detected!("avx512bw")
                && is_x86_feature_detected!("avx512vl")
                && is_x86_feature_detected!("avx512dq")
                && is_x86_feature_detected!("avx512vnni")
            {
                all.push(Self::Avx512Vnni);
            }
            if avx2 {
                all.push(Self::Avx2);
            }
        }
        all.push(Self::Portable);
        all
    }
}

/// Runs `$body` compiled for the chosen level, so plain loops are vectorized for that CPU.
macro_rules! at_level {
    ($level:expr, $body:expr) => {{
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512dq,avx512vnni,avx2,fma,f16c")]
        unsafe fn wide<R>(f: impl FnOnce() -> R) -> R {
            f()
        }
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2,fma,f16c")]
        unsafe fn medium<R>(f: impl FnOnce() -> R) -> R {
            f()
        }
        match $level {
            // SAFETY: a level is only constructed after its CPU features were detected.
            #[cfg(target_arch = "x86_64")]
            Level::Avx512Vnni => unsafe {
                wide(
                    #[inline(always)]
                    || $body,
                )
            },
            #[cfg(target_arch = "x86_64")]
            Level::Avx2 => unsafe {
                medium(
                    #[inline(always)]
                    || $body,
                )
            },
            Level::Portable => $body,
        }
    }};
}

pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from(h >> 10) & 31;
    let frac = u32::from(h) & 1023;
    match (exp, frac) {
        (0, f) => {
            let v = f as f32 * f32::from_bits(0x3380_0000); // 2^-24
            f32::from_bits(v.to_bits() | sign)
        }
        (31, f) => f32::from_bits(sign | 0x7f80_0000 | (f << 13)),
        (e, f) => f32::from_bits(sign | ((e + 112) << 23) | (f << 13)),
    }
}

/// Vectors quantized to eight bits, one scale per 32 values.
#[derive(Default, Clone)]
pub struct Quantized {
    pub width: usize,
    pub data: Vec<i8>,
    pub scales: Vec<f32>,
}

impl Quantized {
    pub fn count(&self) -> usize {
        self.data.len().checked_div(self.width).unwrap_or(0)
    }

    pub fn set(&mut self, level: Level, values: &[f32], width: usize) {
        self.width = width;
        self.data.resize(values.len(), 0);
        self.scales.resize(values.len() / BLOCK, 0.0);
        let (data, scales) = (&mut self.data[..], &mut self.scales[..]);
        at_level!(level, {
            let blocks = values.chunks_exact(BLOCK).zip(data.chunks_exact_mut(BLOCK));
            for ((x, q), scale) in blocks.zip(scales) {
                let mut lanes = [0f32; 8];
                for c in x.chunks_exact(8) {
                    for i in 0..8 {
                        lanes[i] = lanes[i].max(c[i].abs());
                    }
                }
                let peak = lanes.iter().fold(0f32, |a, &b| a.max(b));
                *scale = peak / 127.0;
                let inverse = if peak > 0.0 { 127.0 / peak } else { 0.0 };
                for i in 0..BLOCK {
                    // Adding 1.5 * 2^23 rounds to the nearest integer in the low mantissa bits.
                    q[i] = (x[i] * inverse + 12_582_912.0).to_bits() as i8;
                }
            }
        });
    }

    pub fn row(&self, i: usize) -> (&[i8], &[f32]) {
        let b = self.width / BLOCK;
        (&self.data[i * self.width..][..self.width], &self.scales[i * b..][..b])
    }
}

/// Dot products of one weight row with up to four quantized vectors.
#[inline]
pub fn dot_row(level: Level, row: &[u8], x: &[(&[i8], &[f32])], out: &mut [f32; 4]) {
    let blocks = row.len() / BLOCK_BYTES;
    assert!(row.len() == blocks * BLOCK_BYTES && x.len() <= 4);
    assert!(x.iter().all(|(q, s)| q.len() == blocks * BLOCK && s.len() == blocks));
    // SAFETY: the lengths were just checked and the level implies the CPU features.
    match (level, x.len()) {
        #[cfg(target_arch = "x86_64")]
        (Level::Avx512Vnni, 4) => unsafe { x86::dot_vnni::<4>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx512Vnni, 3) => unsafe { x86::dot_vnni::<3>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx512Vnni, 2) => unsafe { x86::dot_vnni::<2>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx512Vnni, 1) => unsafe { x86::dot_vnni::<1>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx2, 4) => unsafe { x86::dot_avx2::<4>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx2, 3) => unsafe { x86::dot_avx2::<3>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx2, 2) => unsafe { x86::dot_avx2::<2>(row, x, out) },
        #[cfg(target_arch = "x86_64")]
        (Level::Avx2, 1) => unsafe { x86::dot_avx2::<1>(row, x, out) },
        _ => {
            for ((q, scales), out) in x.iter().zip(out) {
                *out = row.chunks_exact(BLOCK_BYTES).zip(q.chunks_exact(BLOCK)).zip(*scales).fold(
                    0.0,
                    |sum, ((w, q), scale)| {
                        let d = f16_to_f32(u16::from_le_bytes([w[0], w[1]]));
                        let dot: i32 =
                            w[2..].iter().zip(q).map(|(&w, &q)| i32::from(w as i8) * i32::from(q)).sum();
                        sum + dot as f32 * d * scale
                    },
                );
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{BLOCK, BLOCK_BYTES};
    use std::arch::x86_64::*;

    /// Two blocks per step. VNNI multiplies unsigned by signed bytes, so inputs are offset by 128
    /// and `128 * sum(weights)`, shared by all inputs, is taken off again. This cannot saturate.
    #[target_feature(enable = "avx512f,avx512bw,avx512vl,avx512dq,avx512vnni,avx2,fma,f16c")]
    pub unsafe fn dot_vnni<const N: usize>(row: &[u8], x: &[(&[i8], &[f32])], out: &mut [f32; 4]) {
        let blocks = row.len() / BLOCK_BYTES;
        let offset = _mm512_set1_epi8(-128);
        let zero = _mm512_setzero_si512();
        let spread = _mm512_setr_epi32(0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1);
        let mut acc = [_mm512_setzero_ps(); N];
        let mut b = 0;
        while b < blocks {
            // Make the common even width visible as a loop invariant. The
            // compiler can then move the odd-tail check out of the hot loop.
            let pair = blocks.is_multiple_of(2) || b + 1 < blocks;
            // SAFETY: block `b` (and `b + 1` when `pair`) is inside `row` and every input.
            unsafe {
                let w = row.as_ptr().add(b * BLOCK_BYTES);
                let first = w.cast::<u16>().read_unaligned();
                let low = _mm512_castsi256_si512(_mm256_loadu_si256(w.add(2).cast()));
                let (weights, second) = if pair {
                    let v = w.add(BLOCK_BYTES);
                    let high = _mm256_loadu_si256(v.add(2).cast());
                    (_mm512_inserti64x4::<1>(low, high), v.cast::<u16>().read_unaligned())
                } else {
                    (_mm512_inserti64x4::<1>(low, _mm256_setzero_si256()), 0)
                };
                let halves = _mm_cvtsi32_si128((u32::from(first) | u32::from(second) << 16) as i32);
                let scale = _mm_cvtph_ps(halves);
                let excess = _mm512_dpbusd_epi32(zero, offset, weights);
                for i in 0..N {
                    let (q, s) = x[i];
                    let (q, s) = (q.as_ptr().add(b * BLOCK), s.as_ptr().add(b));
                    let (input, s) = if pair {
                        (_mm512_loadu_si512(q.cast()), _mm_castsi128_ps(_mm_loadl_epi64(s.cast())))
                    } else {
                        (_mm512_zextsi256_si512(_mm256_loadu_si256(q.cast())), _mm_load_ss(s))
                    };
                    let sum = _mm512_dpbusd_epi32(zero, _mm512_xor_si512(input, offset), weights);
                    let sum = _mm512_cvtepi32_ps(_mm512_sub_epi32(sum, excess));
                    let scale = _mm512_castps128_ps512(_mm_mul_ps(scale, s));
                    acc[i] = _mm512_fmadd_ps(sum, _mm512_permutexvar_ps(spread, scale), acc[i]);
                }
            }
            b += 2;
        }
        for i in 0..N {
            out[i] = _mm512_reduce_add_ps(acc[i]);
        }
    }

    #[target_feature(enable = "avx2,fma,f16c")]
    pub unsafe fn dot_avx2<const N: usize>(row: &[u8], x: &[(&[i8], &[f32])], out: &mut [f32; 4]) {
        let blocks = row.len() / BLOCK_BYTES;
        let ones = _mm256_set1_epi16(1);
        let mut acc = [_mm256_setzero_ps(); N];
        // Reuse each block and its half-precision scale across the batch.
        for b in 0..blocks {
            // SAFETY: dot_row checked all N inputs and the weight row for this block count.
            unsafe {
                let w = row.as_ptr().add(b * BLOCK_BYTES);
                let half = _mm_cvtsi32_si128(i32::from(w.cast::<u16>().read_unaligned()));
                let d = _mm_cvtss_f32(_mm_cvtph_ps(half));
                let weights = _mm256_loadu_si256(w.add(2).cast());
                let magnitude = _mm256_abs_epi8(weights);
                for i in 0..N {
                    let (q, scales) = x[i];
                    let scale = d * scales[b];
                    let input = _mm256_loadu_si256(q.as_ptr().add(b * BLOCK).cast());
                    // Inputs are at most 127 in size, so a pair sum fits in sixteen bits.
                    let pairs = _mm256_maddubs_epi16(magnitude, _mm256_sign_epi8(input, weights));
                    let sum = _mm256_cvtepi32_ps(_mm256_madd_epi16(pairs, ones));
                    acc[i] = _mm256_fmadd_ps(sum, _mm256_set1_ps(scale), acc[i]);
                }
            }
        }
        for i in 0..N {
            let half = _mm_add_ps(_mm256_castps256_ps128(acc[i]), _mm256_extractf128_ps::<1>(acc[i]));
            let half = _mm_add_ps(half, _mm_movehl_ps(half, half));
            out[i] = _mm_cvtss_f32(_mm_add_ss(half, _mm_movehdup_ps(half)));
        }
    }
}

/// e^x, relative error below 3e-7 for finite results. Written so that loops over it vectorize.
#[inline(always)]
fn exp(x: f32) -> f32 {
    let x = x.clamp(-87.0, 88.0);
    let shifted = x * std::f32::consts::LOG2_E + 12_582_912.0;
    let n = shifted - 12_582_912.0;
    let r = x - n * 0.693_359_4 + n * 2.121_944_4e-4;
    let p = 1.0
        + r * (1.0
            + r * (0.5 + r * (0.166_666_67 + r * (0.041_666_67 + r * (0.008_333_334 + r * 0.001_388_9)))));
    p * f32::from_bits(((shifted.to_bits() << 23).wrapping_add(127 << 23)) & 0x7f80_0000)
}

#[inline(always)]
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut lanes = [0f32; 16];
    let (a16, b16) = (a.chunks_exact(16), b.chunks_exact(16));
    let rest: f32 = a16.remainder().iter().zip(b16.remainder()).map(|(x, y)| x * y).sum();
    for (x, y) in a16.zip(b16) {
        for i in 0..16 {
            lanes[i] += x[i] * y[i];
        }
    }
    lanes.iter().sum::<f32>() + rest
}

/// Log of the sum of exponentials.
pub fn log_sum_exp(level: Level, values: &[f32]) -> f32 {
    at_level!(level, {
        let mut top = [f32::NEG_INFINITY; 16];
        let chunks = values.chunks_exact(16);
        let rest = chunks.remainder();
        for c in chunks.clone() {
            for i in 0..16 {
                top[i] = if c[i] > top[i] { c[i] } else { top[i] };
            }
        }
        let peak = top.iter().chain(rest).fold(f32::NEG_INFINITY, |a, &b| a.max(b));
        let mut sum = [0f32; 16];
        for c in chunks {
            for i in 0..16 {
                sum[i] += exp(c[i] - peak);
            }
        }
        peak + (sum.iter().sum::<f32>() + rest.iter().map(|&v| exp(v - peak)).sum::<f32>()).ln()
    })
}

/// `out = rms_norm(x) * weight`
pub fn rms_norm(level: Level, x: &[f32], weight: &[f32], epsilon: f32, out: &mut [f32]) {
    at_level!(level, {
        let scale = 1.0 / (dot(x, x) / x.len() as f32 + epsilon).sqrt();
        for ((o, x), w) in out.iter_mut().zip(x).zip(weight) {
            *o = x * scale * w;
        }
    });
}

pub fn add(level: Level, x: &mut [f32], y: &[f32]) {
    at_level!(level, {
        for (x, y) in x.iter_mut().zip(y) {
            *x += y;
        }
    });
}

/// `gate = silu(gate) * up`
pub fn swiglu(level: Level, gate: &mut [f32], up: &[f32]) {
    at_level!(level, {
        for (g, u) in gate.iter_mut().zip(up) {
            *g = *g / (1.0 + exp(-*g)) * u;
        }
    });
}

/// Rotates neighbouring pairs of each head by the angles of one position.
pub fn rotate(level: Level, x: &mut [f32], turn: &[(f32, f32)]) {
    at_level!(level, {
        for head in x.chunks_exact_mut(turn.len() * 2) {
            for (pair, &(cos, sin)) in head.chunks_exact_mut(2).zip(turn) {
                let (a, b) = (pair[0], pair[1]);
                pair[0] = a * cos - b * sin;
                pair[1] = a * sin + b * cos;
            }
        }
    });
}

/// Attention of one query head over selected rows of the key and value tables.
#[allow(clippy::too_many_arguments)]
pub fn attend(
    level: Level,
    query: &[f32],
    keys: &[f32],
    values: &[f32],
    stride: usize,
    shift: usize,
    rows: &[u32],
    weights: &mut Vec<f32>,
    out: &mut [f32],
) {
    let size = query.len();
    weights.clear();
    weights.resize(rows.len(), 0.0);
    at_level!(level, {
        let scale = 1.0 / (size as f32).sqrt();
        for (w, &row) in weights.iter_mut().zip(rows) {
            *w = dot(query, &keys[row as usize * stride + shift..][..size]) * scale;
        }
        let peak = weights.iter().fold(f32::NEG_INFINITY, |a, &b| a.max(b));
        let mut total = 0.0;
        for w in weights.iter_mut() {
            *w = exp(*w - peak);
            total += *w;
        }
        out.fill(0.0);
        for (w, &row) in weights.iter().zip(rows) {
            let w = w / total;
            for (o, v) in out.iter_mut().zip(&values[row as usize * stride + shift..][..size]) {
                *o += w * v;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, mut seed: u32) -> Vec<f32> {
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 23) as f32 - 1.0
        };
        (0..n).map(|_| next()).collect()
    }

    #[test]
    fn every_level_gives_the_same_dot_product() {
        for blocks in [1usize, 2, 3, 4, 19, 20, 21, 55, 56, 57] {
            // Include -128, which has no positive counterpart, and extreme inputs.
            let mut row = Vec::new();
            for b in 0..blocks {
                row.extend_from_slice(&0x2e66u16.to_le_bytes());
                row.extend((0..BLOCK).map(|i| ((i * 37 + b * 11) as u8).wrapping_add(128)));
            }
            let mut x = Quantized::default();
            let mut values = noise(4 * blocks * BLOCK, 7);
            values[0] = -9.0;
            x.set(Level::Portable, &values, blocks * BLOCK);
            for count in 1..=4 {
                let inputs: Vec<_> = (0..count).map(|i| x.row(i)).collect();
                let mut want = [0.0; 4];
                dot_row(Level::Portable, &row, &inputs, &mut want);
                for level in Level::available() {
                    let mut got = [0.0; 4];
                    dot_row(level, &row, &inputs, &mut got);
                    for (g, w) in got.iter().zip(want) {
                        assert!((g - w).abs() <= 1e-4 * (1.0 + w.abs()), "{level:?} {blocks}: {g} {w}");
                    }
                }
            }
        }
    }

    #[test]
    fn shared_weight_rows_match_single_inputs_bit_for_bit() {
        for blocks in [1, 3, 20, 56] {
            let mut row = Vec::new();
            for b in 0..blocks {
                let scale = [0x3800u16, 0xbc00, 0x0000, 0x2e66][b % 4];
                row.extend_from_slice(&scale.to_le_bytes());
                for i in 0..BLOCK {
                    row.push([128, 128, 127, 127, 0, 5, 251][(b + i) % 7]);
                }
            }
            let width = blocks * BLOCK;
            let mut values = noise(4 * width, 5);
            values[..width].fill(1.);
            values[width..2 * width].fill(-3.);
            values[2 * width..3 * width].fill(0.);
            let mut x = Quantized::default();
            x.set(Level::Portable, &values, width);
            let inputs = [x.row(0), x.row(1), x.row(2), x.row(3)];
            for level in Level::available() {
                let alone = inputs.map(|single| {
                    let mut dots = [0.; 4];
                    dot_row(level, &row, &[single], &mut dots);
                    dots[0]
                });
                for n in 1..=4 {
                    let mut got = [f32::NAN; 4];
                    dot_row(level, &row, &inputs[..n], &mut got);
                    for i in 0..n {
                        assert_eq!(got[i].to_bits(), alone[i].to_bits(), "{level:?} {blocks} {n} {i}");
                    }
                    assert!(got[n..].iter().all(|v| v.is_nan()));
                }
            }
        }
    }

    #[test]
    fn quantizing_is_the_same_at_every_level_and_close_to_the_input() {
        let values = noise(320, 3);
        let mut want = Quantized::default();
        want.set(Level::Portable, &values, 320);
        for level in Level::available() {
            let mut got = Quantized::default();
            got.set(level, &values, 320);
            assert_eq!((&got.data, &got.scales), (&want.data, &want.scales));
        }
        for (i, v) in values.iter().enumerate() {
            let back = f32::from(want.data[i]) * want.scales[i / BLOCK];
            assert!((v - back).abs() <= want.scales[i / BLOCK] * 0.51);
        }
    }

    #[test]
    fn exponentials_and_half_floats_are_accurate() {
        for i in -800..=800 {
            let x = i as f32 / 10.0;
            assert!((exp(x) / x.exp() - 1.0).abs() < 1e-6, "exp({x})");
        }
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0001), 2f32.powi(-24));
        assert_eq!(f16_to_f32(0x7bff), 65504.0);
        let v = noise(1000, 9);
        let want = v.iter().map(|v| f64::from(*v).exp()).sum::<f64>().ln() as f32;
        for level in Level::available() {
            assert!((log_sum_exp(level, &v) - want).abs() < 1e-5);
        }
    }
}
