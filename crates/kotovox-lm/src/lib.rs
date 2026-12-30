//! CPU inference for small Llama models in GGUF, made for input methods: many short, branching
//! prefixes, a few milliseconds per key, and little memory. Weights are memory-mapped and used in
//! place, and a finished prefix keeps only its hidden vector instead of a whole probability table.

mod gguf;
mod kernel;
mod pool;

use gguf::{Dtype, Gguf};
use kernel::{BLOCK, BLOCK_BYTES, Level, Quantized};
use kotovox_core::context::{Features, WIDTH, WINDOW};
use kotovox_core::lm::{LanguageModel, State, Token};
use memmap2::Mmap;
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;

/// Prefixes kept in the ordinary cache, including the context.
const CAPACITY: usize = 1024;
/// Long speech previews can ask for one more block of states. Bound the
/// additional attention history even when using a larger custom model.
const EXTRA_ATTENTION_BYTES: usize = 16 * 1024 * 1024;
/// Characters of preceding text the model sees.
const CONTEXT: usize = 128;
/// Tokens per forward pass. Longer contexts are split.
const BATCH: usize = 32;
/// The context classifier uses only this layer's value projection.
const READING_FROM_END: usize = 4;

fn context_tail(context: &str) -> &str {
    let from = context.char_indices().rev().nth(CONTEXT - 1).map_or(0, |(i, _)| i);
    &context[from..]
}

#[derive(Debug)]
/// Failure opening or validating a local language model.
pub struct Error(String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy)]
struct Matrix {
    offset: usize,
    cols: usize,
    rows: usize,
}

struct Layer {
    attn_norm: Vec<f32>,
    ffn_norm: Vec<f32>,
    query: Matrix,
    key: Matrix,
    value: Matrix,
    output: Matrix,
    gate: Matrix,
    up: Matrix,
    down: Matrix,
    keys: Vec<f32>,
    values: Vec<f32>,
}

struct Prefix {
    parent: Option<State>,
    token: Token,
    position: u32,
    generation: u64,
    ready: bool,
    /// Log of the normalizer, once the output layer has run for this prefix.
    normalizer: Option<f32>,
    // Successive keys usually ask for exactly the same glyphs at earlier positions.
    // Keep one bounded slice, never a full vocabulary per state.
    tokens: Vec<Token>,
    scores: Vec<f32>,
}

/// Buffers reused by every forward pass.
#[derive(Default)]
struct Scratch {
    x: Vec<f32>,
    norm: Vec<f32>,
    q: Vec<f32>,
    k: Vec<f32>,
    v: Vec<f32>,
    attended: Vec<f32>,
    out: Vec<f32>,
    gate: Vec<f32>,
    up: Vec<f32>,
    logits: Vec<f32>,
    input: Quantized,
}

/// CPU decoder for quantized character-level Llama models with tied embeddings.
pub struct Llama {
    file: Mmap,
    level: Level,
    pool: pool::Pool,
    ids: HashMap<String, Token>,
    embedding: Matrix,
    output_norm: Vec<f32>,
    layers: Vec<Layer>,
    bos: Token,
    unknown: Token,
    width: usize,
    heads: usize,
    kv_heads: usize,
    head_size: usize,
    epsilon: f32,
    frequencies: Vec<f32>,
    prefixes: Vec<Prefix>,
    limit: usize,
    generation: u64,
    pending: Vec<usize>,
    unused: Vec<usize>,
    children: HashMap<(State, Token), State>,
    hidden: Quantized,
    context: String,
    // An edit can reuse its own reading. The unfinished rows remain pending
    // and can never be used for candidate scores.
    reading: Option<State>,
    evaluated: usize,
    scratch: Scratch,
}

/// Lets workers write to disjoint parts of one buffer.
#[derive(Clone, Copy)]
struct Shared(*mut f32, usize);
// SAFETY: users only create non-overlapping slices from it, see `slice`.
unsafe impl Send for Shared {}
// SAFETY: each matrix range belongs to one claim until the pool joins it.
unsafe impl Sync for Shared {}
impl Shared {
    fn new(data: &mut [f32]) -> Self {
        Self(data.as_mut_ptr(), data.len())
    }
    /// # Safety
    /// No other thread may access the same range while the slice is alive.
    #[allow(clippy::mut_from_ref)]
    unsafe fn slice(&self, start: usize, len: usize) -> &mut [f32] {
        assert!(start.checked_add(len).is_some_and(|end| end <= self.1));
        // SAFETY: in bounds, and exclusive by the caller's promise.
        unsafe { std::slice::from_raw_parts_mut(self.0.add(start), len) }
    }
}

fn share(total: usize, worker: usize, workers: usize) -> std::ops::Range<usize> {
    total * worker / workers..total * (worker + 1) / workers
}

/// Multiplies all inputs by several matrices in one parallel step. `out[i * rows + r]` receives
/// row `r` for input `i`.
fn multiply<const N: usize>(
    pool: &mut pool::Pool,
    level: Level,
    file: &[u8],
    input: &Quantized,
    jobs: &mut [(Matrix, &mut Vec<f32>); N],
) {
    let n = input.count();
    let jobs = jobs.each_mut().map(|(m, out)| {
        assert_eq!(m.cols, input.width);
        out.resize(n * m.rows, 0.0);
        (*m, Shared::new(out))
    });
    let inputs = std::array::from_fn::<_, BATCH, _>(|i| input.row(i.min(n - 1)));
    let workers = pool.size();
    pool.run(&|worker| {
        for (m, out) in &jobs {
            let bytes = m.cols / BLOCK * BLOCK_BYTES;
            for r in share(m.rows, worker, workers) {
                let row = &file[m.offset + r * bytes..][..bytes];
                for (chunk, group) in inputs[..n].chunks(4).enumerate() {
                    let mut dots = [0.0; 4];
                    kernel::dot_row(level, row, group, &mut dots);
                    for (j, &dot) in dots[..group.len()].iter().enumerate() {
                        // SAFETY: row `r` belongs to this worker only.
                        unsafe { out.slice((chunk * 4 + j) * m.rows + r, 1)[0] = dot };
                    }
                }
            }
        }
    });
}

// A recycled cache slot may precede its parent. Store each row by handle
// while computing batches in append order.
fn store_rows<T: Copy + Default>(
    rows: &mut Vec<T>,
    slots: usize,
    batch: &[usize],
    input: &[T],
    width: usize,
) {
    rows.resize(slots * width, T::default());
    for (&i, row) in batch.iter().zip(input.chunks_exact(width)) {
        rows[i * width..][..width].copy_from_slice(row);
    }
}

impl Llama {
    /// Load a GGUF file with up to 32 workers. Replace live model files by rename.
    pub fn load(path: &Path, threads: usize) -> Result<Self, Error> {
        let fail = |e: String| Error(format!("{}: {e}", path.display()));
        let file = File::open(path).map_err(|e| fail(e.to_string()))?;
        // SAFETY: models are installed files that nobody edits in place while they are in use.
        let file = unsafe { Mmap::map(&file) }.map_err(|e| fail(e.to_string()))?;
        Self::build(file, threads, Level::detect()).map_err(fail)
    }

    fn build(file: Mmap, threads: usize, level: Level) -> Result<Self, String> {
        let g = Gguf::parse(&file)?;
        if g.text("general.architecture")? != "llama" || g.text("tokenizer.ggml.model")? != "bert" {
            return Err("only character-level Llama models are supported".into());
        }
        let size = |key: &str, max: usize| match g.uint(key)? {
            v if (1..=max).contains(&v) => Ok(v),
            v => Err(format!("{key} = {v} is out of range")),
        };
        let layer_count = size("llama.block_count", 128)?;
        let trained = size("llama.context_length", 1 << 20)?;
        let width = size("llama.embedding_length", 8192)?;
        let ffn = size("llama.feed_forward_length", 65536)?;
        let heads = size("llama.attention.head_count", width)?;
        let kv_heads = size("llama.attention.head_count_kv", heads)?;
        let head_size = width / heads;
        if !width.is_multiple_of(heads)
            || !heads.is_multiple_of(kv_heads)
            || !head_size.is_multiple_of(2)
            || g.uint("llama.rope.dimension_count")? != head_size
            || trained <= CONTEXT + 64
        {
            return Err("unsupported model shape".into());
        }
        if g.tensors.len() != 2 + 9 * layer_count {
            return Err("unexpected tensors: only tied, bias-free Llama models work".into());
        }
        let matrix = |name: String, cols: usize, rows: usize| match g.tensors.get(&name) {
            Some(t) if t.dtype == Dtype::Q8_0 && t.dims == [cols, rows] => {
                Ok(Matrix { offset: t.offset, cols, rows })
            }
            _ => Err(format!("{name}: missing, or not a Q8_0 matrix of {cols}x{rows}")),
        };
        let vector = |name: String| match g.tensors.get(&name) {
            Some(t) if t.dtype == Dtype::F32 && t.dims == [width] => Ok(file[t.offset..][..t.bytes]
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect::<Vec<_>>()),
            _ => Err(format!("{name}: missing or invalid")),
        };
        let words = g.strings("tokenizer.ggml.tokens")?;
        let ids: HashMap<_, _> = words.iter().cloned().zip(0..).collect();
        if ids.len() != words.len() {
            return Err("duplicate tokens".into());
        }
        let special = |key: &str| match g.uint(key)? {
            v if v < words.len() => Ok(v as Token),
            _ => Err(format!("{key} is out of range")),
        };
        let kv_width = kv_heads * head_size;
        let layers = (0..layer_count)
            .map(|i| {
                let m = |name: &str, c, r| matrix(format!("blk.{i}.{name}.weight"), c, r);
                Ok(Layer {
                    attn_norm: vector(format!("blk.{i}.attn_norm.weight"))?,
                    ffn_norm: vector(format!("blk.{i}.ffn_norm.weight"))?,
                    query: m("attn_q", width, width)?,
                    key: m("attn_k", width, kv_width)?,
                    value: m("attn_v", width, kv_width)?,
                    output: m("attn_output", width, width)?,
                    gate: m("ffn_gate", width, ffn)?,
                    up: m("ffn_up", width, ffn)?,
                    down: m("ffn_down", ffn, width)?,
                    // Start at a whole batch so doubling reaches CAPACITY exactly.
                    // A first batch of e.g. 17 rows would grow to 1088 rows instead.
                    keys: Vec::with_capacity(kv_width * BATCH),
                    values: Vec::with_capacity(kv_width * BATCH),
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let base = g.float("llama.rope.freq_base")?;
        let frequencies = (0..head_size / 2).map(|i| base.powf(-2.0 * i as f32 / head_size as f32)).collect();
        Ok(Self {
            embedding: matrix("token_embd.weight".into(), width, words.len())?,
            output_norm: vector("output_norm.weight".into())?,
            layers,
            bos: special("tokenizer.ggml.bos_token_id")?,
            unknown: special("tokenizer.ggml.unknown_token_id")?,
            epsilon: g.float("llama.attention.layer_norm_rms_epsilon")?,
            pool: pool::Pool::new(threads.clamp(1, 32)),
            ids,
            level,
            width,
            heads,
            kv_heads,
            head_size,
            frequencies,
            prefixes: Vec::new(),
            limit: CAPACITY,
            generation: 0,
            pending: Vec::new(),
            unused: Vec::new(),
            children: HashMap::new(),
            hidden: Quantized {
                width,
                data: Vec::with_capacity(width * BATCH),
                scales: Vec::with_capacity(width / BLOCK * BATCH),
            },
            context: String::new(),
            reading: None,
            evaluated: 0,
            scratch: Scratch::default(),
            file,
        })
    }

    /// The number of prefixes run through the model so far, for benchmarks and tests.
    pub fn evaluated(&self) -> usize {
        self.evaluated
    }

    fn row(&self, m: Matrix, r: usize) -> &[u8] {
        let bytes = m.cols / BLOCK * BLOCK_BYTES;
        &self.file[m.offset + r * bytes..][..bytes]
    }

    fn child(&mut self, parent: Option<State>, token: Token) -> State {
        let cached = match parent {
            Some(p) => {
                assert_eq!(self.prefixes[p as usize].generation, self.generation, "stale prefix");
                self.children.get(&(p, token)).copied()
            }
            None => (!self.prefixes.is_empty()).then_some(0),
        };
        if let Some(state) = cached {
            self.prefixes[state as usize].generation = self.generation;
            return state;
        }
        let prefix = Prefix {
            parent,
            token,
            position: parent.map_or(0, |p| self.prefixes[p as usize].position + 1),
            generation: self.generation,
            ready: false,
            normalizer: None,
            tokens: Vec::new(),
            scores: Vec::new(),
        };
        let i = if self.prefixes.len() < self.limit {
            self.prefixes.push(prefix);
            self.prefixes.len() - 1
        } else {
            let i = self.recycle();
            self.prefixes[i] = prefix;
            i
        };
        self.pending.push(i);
        if let Some(p) = parent {
            self.children.insert((p, token), i as State);
        }
        i as State
    }

    // Every lookup starts at the root, so ancestors are at least as recent as
    // their descendants. Evict the oldest generation first, deepest first on
    // ties. Every recycled slot is then a leaf, even for interleaved branches.
    fn recycle(&mut self) -> usize {
        if self.unused.is_empty() {
            self.unused
                .extend((1..self.prefixes.len()).filter(|&i| self.prefixes[i].generation != self.generation));
            self.unused.sort_unstable_by_key(|&i| {
                let p = &self.prefixes[i];
                (std::cmp::Reverse(p.generation), p.position)
            });
        }
        while let Some(i) = self.unused.pop() {
            let p = &self.prefixes[i];
            // A cache hit after sorting makes this handle live again.
            if p.generation != self.generation {
                self.children.remove(&(p.parent.unwrap(), p.token));
                return i;
            }
        }
        panic!("search asked for more states than it reserved");
    }

    fn queue_context(&mut self, context: &str) -> State {
        let context = context_tail(context);
        let related = context.starts_with(&self.context) || self.context.starts_with(context);
        if !related || !self.pending.is_empty() {
            self.clear();
        }
        self.generation += 1;
        self.unused.clear();
        context.clone_into(&mut self.context);
        let mut state = self.child(None, self.bos);
        let mut buffer = [0u8; 4];
        for c in context.chars() {
            let token = self.token(c.encode_utf8(&mut buffer));
            state = self.append(state, token);
        }
        state
    }

    fn forward(&mut self, project: bool) {
        if self.pending.is_empty() {
            return;
        }
        self.reading = None;
        let mut pending = std::mem::take(&mut self.pending);
        for batch in pending.chunks(BATCH) {
            self.step(batch, None);
            if project {
                self.project(batch);
            }
            for &i in batch {
                self.prefixes[i].ready = true;
            }
            self.evaluated += batch.len();
        }
        pending.clear();
        self.pending = pending;
    }

    fn step(&mut self, batch: &[usize], stop_at_value: Option<usize>) {
        let (n, level, width, size) = (batch.len(), self.level, self.width, self.head_size);
        let kv_width = self.kv_heads * size;
        let mut s = std::mem::take(&mut self.scratch);
        s.x.resize(n * width, 0.0);
        s.norm.resize(n * width, 0.0);
        s.attended.resize(n * width, 0.0);

        let mut turns = Vec::with_capacity(n);
        let mut ancestors = Vec::with_capacity(n);
        for (i, &state) in batch.iter().enumerate() {
            let prefix = &self.prefixes[state];
            let row = self.row(self.embedding, prefix.token as usize);
            for (b, out) in row.chunks_exact(BLOCK_BYTES).zip(s.x[i * width..].chunks_exact_mut(BLOCK)) {
                let scale = kernel::f16_to_f32(u16::from_le_bytes([b[0], b[1]]));
                for (o, &w) in out.iter_mut().zip(&b[2..]) {
                    *o = f32::from(w as i8) * scale;
                }
            }
            let position = prefix.position as f32;
            let turn = self.frequencies.iter().map(|f| {
                let (sin, cos) = (position * f).sin_cos();
                (cos, sin)
            });
            turns.push(turn.collect::<Vec<_>>());
            // A prefix sees only its own ancestors, never the other candidates in the batch.
            let mut path = vec![state as u32];
            while let Some(p) = self.prefixes[*path.last().unwrap() as usize].parent {
                path.push(p);
            }
            path.reverse();
            ancestors.push(path);
        }

        for (index, layer) in self.layers.iter_mut().enumerate() {
            for i in 0..n {
                let range = i * width..(i + 1) * width;
                let (x, out) = (&s.x[range.clone()], &mut s.norm[range]);
                kernel::rms_norm(level, x, &layer.attn_norm, self.epsilon, out);
            }
            s.input.set(level, &s.norm, width);
            if stop_at_value == Some(index) {
                // No attention, feed-forward or subsequent layer can change
                // the value vectors already produced for this edit.
                multiply(&mut self.pool, level, &self.file, &s.input, &mut [(layer.value, &mut s.v)]);
                store_rows(&mut layer.values, self.prefixes.len(), batch, &s.v, kv_width);
                self.scratch = s;
                return;
            }
            let mut jobs = [(layer.query, &mut s.q), (layer.key, &mut s.k), (layer.value, &mut s.v)];
            multiply(&mut self.pool, level, &self.file, &s.input, &mut jobs);
            for (i, turn) in turns.iter().enumerate() {
                kernel::rotate(level, &mut s.q[i * width..][..width], turn);
                kernel::rotate(level, &mut s.k[i * kv_width..][..kv_width], turn);
            }
            store_rows(&mut layer.keys, self.prefixes.len(), batch, &s.k, kv_width);
            store_rows(&mut layer.values, self.prefixes.len(), batch, &s.v, kv_width);

            let (heads, group) = (self.heads, self.heads / self.kv_heads);
            let (q, keys, values) = (&s.q, &layer.keys, &layer.values);
            let attended = Shared::new(&mut s.attended);
            let attend = |heads: std::ops::Range<usize>| {
                let mut weights = Vec::new();
                for job in heads {
                    let (i, h) = (job / self.heads, job % self.heads);
                    // SAFETY: each job owns the output of one head.
                    let out = unsafe { attended.slice(i * width + h * size, size) };
                    let query = &q[i * width + h * size..][..size];
                    let shift = h / group * size;
                    let rows = &ancestors[i];
                    kernel::attend(level, query, keys, values, kv_width, shift, rows, &mut weights, out);
                }
            };
            // Short paths are cheaper than waking the workers.
            if ancestors.iter().map(Vec::len).sum::<usize>() < 256 {
                attend(0..n * heads);
            } else {
                let workers = self.pool.size();
                self.pool.run(&|w| attend(share(n * heads, w, workers)));
            }
            s.input.set(level, &s.attended, width);
            multiply(&mut self.pool, level, &self.file, &s.input, &mut [(layer.output, &mut s.out)]);
            kernel::add(level, &mut s.x, &s.out);

            for i in 0..n {
                let range = i * width..(i + 1) * width;
                let (x, out) = (&s.x[range.clone()], &mut s.norm[range]);
                kernel::rms_norm(level, x, &layer.ffn_norm, self.epsilon, out);
            }
            s.input.set(level, &s.norm, width);
            let mut jobs = [(layer.gate, &mut s.gate), (layer.up, &mut s.up)];
            multiply(&mut self.pool, level, &self.file, &s.input, &mut jobs);
            kernel::swiglu(level, &mut s.gate, &s.up);
            s.input.set(level, &s.gate, layer.down.cols);
            multiply(&mut self.pool, level, &self.file, &s.input, &mut [(layer.down, &mut s.out)]);
            kernel::add(level, &mut s.x, &s.out);
        }
        for i in 0..n {
            let range = i * width..(i + 1) * width;
            let (x, out) = (&s.x[range.clone()], &mut s.norm[range]);
            kernel::rms_norm(level, x, &self.output_norm, self.epsilon, out);
        }
        s.input.set(level, &s.norm, width);
        store_rows(&mut self.hidden.data, self.prefixes.len(), batch, &s.input.data, width);
        store_rows(&mut self.hidden.scales, self.prefixes.len(), batch, &s.input.scales, width / BLOCK);
        self.scratch = s;
    }

    // Late attention values encode the use of the words so far, even across
    // paraphrases. Only read rows along this branch of the decoder tree.
    // The layer and decay were selected on the development prefixes.
    fn with_reading(&self, lexical: Features, before: &str, mut state: State) -> Features {
        const DECAY: f32 = 0.65;
        let Some(layer) = self.layers.iter().rev().nth(READING_FROM_END - 1) else { return lexical };
        if self.kv_heads * self.head_size != WIDTH {
            return lexical;
        }
        let mut sum = [0.0; WIDTH];
        let mut weight = 1.0;
        let edit = self.reading == Some(state);
        for c in before.chars().rev().take(WINDOW) {
            if matches!(c, '\n' | '\r' | '。' | '！' | '？' | '!' | '?' | '.') {
                break;
            }
            let i = state as usize;
            let Some(node) = self.prefixes.get(i).filter(|p| p.ready || edit) else { return lexical };
            let Some(parent) = node.parent else { break };
            state = parent;
            let row = &layer.values[i * WIDTH..(i + 1) * WIDTH];
            let norm = row.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > f32::EPSILON {
                let scale = weight / norm;
                for (out, x) in sum.iter_mut().zip(row) {
                    *out += x * scale;
                }
                weight *= DECAY;
            }
        }
        lexical.with_meaning(sum)
    }

    /// Project the hidden vectors already in scratch, in batch order.
    fn project(&mut self, states: &[usize]) {
        let s = &mut self.scratch;
        let mut jobs = [(self.embedding, &mut s.logits)];
        multiply(&mut self.pool, self.level, &self.file, &s.input, &mut jobs);
        for (&state, logits) in states.iter().zip(s.logits.chunks_exact(self.embedding.rows)) {
            self.prefixes[state].normalizer = Some(kernel::log_sum_exp(self.level, logits));
        }
    }
}

impl LanguageModel for Llama {
    fn correction_features(&mut self, before: &str) -> Option<Features> {
        let start = before.char_indices().rev().nth(WINDOW - 1).map_or(0, |(i, _)| i);
        let before = &before[start..];
        let lexical = self.features(before)?;
        if self.kv_heads * self.head_size != WIDTH || self.layers.len() < READING_FROM_END {
            return Some(lexical);
        }
        if let Some(state) = self.reading.filter(|_| self.context == before) {
            return Some(self.with_reading(lexical, before, state));
        }
        let state = self.queue_context(before);
        if !self.pending.is_empty() {
            let pending = std::mem::take(&mut self.pending);
            let layer = self.layers.len() - READING_FROM_END;
            for batch in pending.chunks(BATCH) {
                self.step(batch, Some(layer));
            }
            self.pending = pending;
            self.reading = Some(state);
        }
        Some(self.with_reading(lexical, before, state))
    }

    fn prefix_features(&self, before: &str, state: Option<State>) -> Option<Features> {
        let lexical = self.features(before)?;
        Some(match state {
            Some(state) if self.reading.is_none() => self.with_reading(lexical, before, state),
            _ => lexical,
        })
    }

    fn features(&self, before: &str) -> Option<Features> {
        let mut vector = [0.0; WIDTH];
        let mut weight = 1.0;
        let mut right: Option<[f32; WIDTH]> = None;
        // Signed products encode adjacent characters in the same space as
        // single characters. Rotate each side by a different odd offset so
        // the order matters and every dimension of the 128-vector is used.
        const LEFT: usize = 17;
        const RIGHT: usize = 31;
        // A pair one position further back is weaker evidence than the
        // same pair immediately before a name. Use a coprime stride.
        const STRIDE: usize = 13;
        let mut offset = 0;
        let pair_scale = 2.0 / (WIDTH as f32).sqrt();
        // Pool a short suffix of input embeddings, with the nearest word
        // strongest. Only a learned alternative pays for these row reads.
        for c in before.chars().rev().take(WINDOW) {
            if matches!(c, '\n' | '\r' | '。' | '！' | '？' | '!' | '?' | '.') {
                break;
            }
            if !c.is_alphabetic() {
                continue;
            }
            let Some(token) = self.token(c.to_ascii_lowercase().encode_utf8(&mut [0; 4])) else { continue };
            let row = self.row(self.embedding, token as usize);
            let mut current = [0.0; WIDTH];
            // Fold Q8 blocks into a fixed-size signed projection.
            for (i, b) in row.chunks_exact(BLOCK_BYTES).enumerate() {
                let sign = if (i * BLOCK / WIDTH).count_ones().is_multiple_of(2) { 1.0 } else { -1.0 };
                let scale = sign * kernel::f16_to_f32(u16::from_le_bytes([b[0], b[1]]));
                let start = i * BLOCK % WIDTH;
                for (value, &w) in current[start..].iter_mut().zip(&b[2..]) {
                    *value += f32::from(w as i8) * scale;
                }
            }
            // A frequent last character alone must not outweigh all earlier
            // evidence when two phrases end the same way.
            let norm = current.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm <= f32::EPSILON || !norm.is_finite() {
                continue;
            }
            let current = current.map(|v| v / norm);
            for (sum, x) in vector.iter_mut().zip(&current) {
                *sum += weight * x;
            }
            if let Some(next) = &right {
                for (i, sum) in vector.iter_mut().enumerate() {
                    let a = current[(i + LEFT + offset) % WIDTH];
                    let b = next[(i + RIGHT + offset) % WIDTH];
                    // signum(0.0) is +1. Missing or quantized-away values
                    // must not introduce a spurious common feature.
                    if a != 0.0 && b != 0.0 {
                        *sum += weight * pair_scale * a.signum() * b.signum();
                    }
                }
            }
            right = Some(current);
            offset += STRIDE;
            weight *= 0.78;
        }
        Features::normalized(vector)
    }

    fn token(&self, piece: &str) -> Option<Token> {
        self.ids.get(piece).copied()
    }

    fn vocab_size(&self) -> usize {
        self.embedding.rows
    }

    fn search_capacity(&self) -> usize {
        CAPACITY - CONTEXT - 1
    }

    fn extend_search(&mut self) -> usize {
        // Keep the same upper bound across repeated requests. Doubling
        // matches the growth of the row buffers. Allocate as rows arrive.
        let row = self.layers.len() * self.kv_heads * self.head_size * size_of::<[f32; 2]>();
        if row <= EXTRA_ATTENTION_BYTES / CAPACITY {
            self.limit = 2 * CAPACITY;
        }
        self.limit - CONTEXT - 1
    }

    fn can_reuse_scores(&self, context: &str) -> bool {
        self.reading.is_none() && self.context == context_tail(context)
    }

    fn begin(&mut self, context: &str, reserve: usize) -> State {
        assert!(reserve <= self.search_capacity());
        let state = self.queue_context(context);
        self.forward(false);
        state
    }

    fn append(&mut self, state: State, token: Option<Token>) -> State {
        self.child(Some(state), token.unwrap_or(self.unknown))
    }

    fn evaluate(&mut self) {
        self.forward(true);
    }

    fn log_probs(&mut self, state: State, tokens: &[Token], out: &mut Vec<f32>) {
        let i = state as usize;
        assert!(self.prefixes[i].ready, "state was not evaluated");
        out.clear();
        if tokens == self.prefixes[i].tokens {
            out.extend_from_slice(&self.prefixes[i].scores);
            return;
        }
        if self.prefixes[i].normalizer.is_none() {
            let (data, scales) = self.hidden.row(i);
            let input = &mut self.scratch.input;
            input.width = self.width;
            data.clone_into(&mut input.data);
            scales.clone_into(&mut input.scales);
            self.project(&[i]);
        }
        let normalizer = self.prefixes[i].normalizer.unwrap();
        let input = [self.hidden.row(i)];
        out.extend(tokens.iter().map(|&t| {
            let mut dots = [0.0; 4];
            kernel::dot_row(self.level, self.row(self.embedding, t as usize), &input, &mut dots);
            dots[0] - normalizer
        }));
        // At most 2 KiB of cached scores and token ids per state. Ignore individual
        // probes for Latin letters and context, which would evict the syllable.
        if (2..=256).contains(&tokens.len()) {
            let prefix = &mut self.prefixes[i];
            tokens.clone_into(&mut prefix.tokens);
            out.clone_into(&mut prefix.scores);
        }
    }

    fn clear(&mut self) {
        self.reading = None;
        self.limit = CAPACITY;
        self.pending.clear();
        self.unused.clear();
        self.generation = 0;
        if self.prefixes.is_empty() {
            return;
        }
        self.prefixes.clear();
        self.children.clear();
        self.context.clear();
        self.hidden.data.fill(0);
        self.hidden.scales.fill(0.0);
        for layer in &mut self.layers {
            layer.keys.fill(0.0);
            layer.values.fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotovox_core::lm::LanguageModel;

    #[test]
    fn uneven_matrix_ranges_match_a_serial_run_on_every_available_kernel() {
        // The second job has fewer rows than workers. Both have an odd
        // number of blocks per row, and seven inputs leave a partial group.
        let width = 3 * BLOCK;
        let a = Matrix { offset: 0, cols: width, rows: 17 };
        let b = Matrix { offset: 17 * 3 * BLOCK_BYTES, cols: width, rows: 2 };
        let mut file = vec![0; (a.rows + b.rows) * 3 * BLOCK_BYTES];
        for (i, block) in file.chunks_exact_mut(BLOCK_BYTES).enumerate() {
            block[..2].copy_from_slice(&(0x3000 + i as u16).to_le_bytes());
            for (j, w) in block[2..].iter_mut().enumerate() {
                *w = (i * 31 + j * 17) as u8;
            }
        }
        let mut serial = pool::Pool::new(1);
        let mut team = pool::Pool::new(4);
        for level in Level::available() {
            for n in [1, 4, 7, BATCH] {
                let values: Vec<_> = (0..n * width).map(|i| (i % 37) as f32 - 18.).collect();
                let mut input = Quantized::default();
                input.set(level, &values, width);
                let mut reference = (Vec::new(), Vec::new());
                multiply(
                    &mut serial,
                    level,
                    &file,
                    &input,
                    &mut [(a, &mut reference.0), (b, &mut reference.1)],
                );
                for _ in 0..8 {
                    let mut result = (vec![f32::NAN; a.rows * n], vec![f32::NAN; b.rows * n]);
                    multiply(&mut team, level, &file, &input, &mut [(a, &mut result.0), (b, &mut result.1)]);
                    assert_eq!(result, reference);
                }
            }
        }
    }

    // Three distinguishable embeddings and no transformer layers. This exercises
    // real quantization, output projection and caching without downloading a model.
    fn tiny() -> Llama {
        let mut file = memmap2::MmapMut::map_anon(BLOCK * BLOCK_BYTES).unwrap();
        for (i, row) in file.chunks_exact_mut(BLOCK_BYTES).enumerate() {
            row[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
            row[2 + i] = 1;
        }
        Llama {
            file: file.make_read_only().unwrap(),
            level: Level::detect(),
            pool: pool::Pool::new(2),
            ids: [("甲".into(), 1), ("乙".into(), 2)].into(),
            embedding: Matrix { offset: 0, cols: BLOCK, rows: 3 },
            output_norm: vec![1.0; BLOCK],
            layers: Vec::new(),
            bos: 0,
            unknown: 0,
            width: BLOCK,
            heads: 1,
            kv_heads: 1,
            head_size: BLOCK,
            epsilon: 1e-5,
            frequencies: vec![0.0; BLOCK / 2],
            prefixes: Vec::new(),
            limit: CAPACITY,
            generation: 0,
            pending: Vec::new(),
            unused: Vec::new(),
            children: HashMap::new(),
            hidden: Quantized { width: BLOCK, ..Default::default() },
            context: String::new(),
            reading: None,
            evaluated: 0,
            scratch: Scratch::default(),
        }
    }

    #[test]
    fn dictation_features_do_not_advance_typing_or_cross_sentences() {
        let model = tiny();
        let mut rank = kotovox_core::context::Preference::default();
        let cue = model.features("甲 ").unwrap();
        rank.observe(&cue, true);
        assert!(rank.score(&model.features("乙。甲").unwrap()) > 0.90);
        assert!(model.features("甲。").is_none());
        assert!(model.features("001-123").is_none());
        assert_eq!(model.evaluated(), 0);
    }

    #[test]
    fn edits_stop_at_the_value_projection_and_never_cache_partial_typing_scores() {
        let mut model = tiny();
        // One attention layer followed by the four layers from which the
        // first value projection is read. Use an identity matrix throughout.
        let mut file = memmap2::MmapMut::map_anon(WIDTH * WIDTH / BLOCK * BLOCK_BYTES).unwrap();
        for (i, row) in file.chunks_exact_mut(WIDTH / BLOCK * BLOCK_BYTES).enumerate() {
            let block = &mut row[i / BLOCK * BLOCK_BYTES..];
            block[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
            block[2 + i % BLOCK] = 1;
        }
        model.file = file.make_read_only().unwrap();
        model.width = WIDTH;
        model.embedding.cols = WIDTH;
        model.head_size = WIDTH;
        model.hidden.width = WIDTH;
        model.output_norm.resize(WIDTH, 1.);
        model.frequencies.resize(WIDTH / 2, 0.);
        let m = Matrix { offset: 0, cols: WIDTH, rows: WIDTH };
        model.layers = (0..=READING_FROM_END)
            .map(|_| Layer {
                attn_norm: vec![1.; WIDTH],
                ffn_norm: vec![1.; WIDTH],
                query: m,
                key: m,
                value: m,
                output: m,
                gate: m,
                up: m,
                down: m,
                keys: Vec::new(),
                values: Vec::new(),
            })
            .collect();

        let text = "甲乙甲";
        let fast = model.correction_features(text).unwrap();
        assert!(model.layers[1].keys.is_empty() && !model.layers[1].values.is_empty());
        assert!(model.layers[2].values.is_empty() && model.hidden.data.is_empty());
        assert!(!model.can_reuse_scores(text));
        assert!(model.prefixes.iter().all(|p| !p.ready));
        assert!(model.correction_features(text).unwrap() == fast);
        assert!(model.prefix_features(text, model.reading) == model.features(text));

        let root = model.begin(text, 1);
        assert!(model.can_reuse_scores(text));
        assert!(model.prefix_features(text, Some(root)).unwrap() == fast);
        assert!(model.correction_features(text).unwrap() == fast);
        let mut expected = Vec::new();
        model.log_probs(root, &[0, 1, 2], &mut expected);
        let extended = model.correction_features("甲乙甲乙").unwrap();
        assert!(!model.can_reuse_scores("甲乙甲乙"));
        model.clear();
        assert!(model.reading.is_none() && model.pending.is_empty());
        let root = model.begin(text, 1);
        let mut actual = Vec::new();
        model.log_probs(root, &[0, 1, 2], &mut actual);
        assert_eq!(actual, expected);
        let child = model.append(root, Some(2));
        model.evaluate();
        assert!(model.prefix_features("甲乙甲乙", Some(child)).unwrap() == extended);
    }

    #[test]
    fn two_corrections_can_share_their_last_character() {
        let mut model = tiny();
        // Full-width orthogonal rows for the two tokens, without a model download.
        model.embedding.cols = WIDTH;
        let mut file = memmap2::MmapMut::map_anon(BLOCK * BLOCK_BYTES).unwrap();
        for (i, row) in file.chunks_exact_mut(BLOCK_BYTES).enumerate() {
            row[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
            for (j, byte) in row[2..].iter_mut().enumerate() {
                let token = i / (WIDTH / BLOCK);
                *byte = if (j >> token) & 1 == 0 { 1 } else { (-1i8) as u8 };
            }
        }
        model.file = file.make_read_only().unwrap();
        let mut rank = kotovox_core::context::Preference::default();
        let a = model.features("甲乙甲").unwrap();
        let b = model.features("乙甲甲").unwrap();
        rank.observe(&a, true);
        rank.observe(&b, false);
        assert!(rank.score(&a) > 0.0, "prior preference {}", rank.score(&a));
        assert!(rank.score(&b) < -0.8);
    }

    #[test]
    fn cache_is_specific_to_state_and_token_order_and_clears_on_reset() {
        let mut model = tiny();
        let root = model.begin("甲", 2);
        let mut scores = Vec::new();
        model.log_probs(root, &[1, 2], &mut scores);
        assert!(scores[0] > scores[1]);
        let expected = scores.clone();
        let child = model.append(root, Some(2));
        model.evaluate();
        model.log_probs(child, &[1, 2], &mut scores);
        assert!(scores[1] > scores[0]);
        let count = model.evaluated();
        assert_eq!(model.begin("甲", 2), root);
        model.log_probs(root, &[1], &mut scores);
        model.log_probs(root, &[1, 2], &mut scores);
        assert_eq!(scores, expected);
        model.log_probs(root, &[2, 1], &mut scores);
        assert_eq!(scores, [expected[1], expected[0]]);
        assert_eq!(model.evaluated(), count);
        model.clear();
        assert!(model.children.is_empty() && model.prefixes.is_empty() && model.context.is_empty());
        assert!(model.hidden.data.iter().all(|&v| v == 0));
        let new = model.begin("乙", 0);
        model.log_probs(new, &[1, 2], &mut scores);
        assert!(scores[1] > scores[0]);
    }

    #[test]
    fn extending_a_full_search_keeps_its_states_and_stops_at_two_blocks() {
        let mut model = tiny();
        let context = "甲".repeat(CONTEXT);
        let budget = model.search_capacity();
        let root = model.begin(&context, budget);
        let mut tip = root;
        for _ in 0..budget {
            tip = model.append(tip, Some(2));
        }
        model.evaluate();
        let mut expected = Vec::new();
        model.log_probs(tip, &[2, 1], &mut expected);
        let extra = model.extend_search() - budget;
        assert_eq!(extra, CAPACITY);
        assert_eq!(model.prefixes.len(), CAPACITY);
        assert_eq!(model.extend_search(), budget + extra);
        for _ in 0..extra {
            tip = model.append(tip, Some(1));
        }
        model.evaluate();
        assert_eq!(model.prefixes.len(), 2 * CAPACITY);
        let count = model.evaluated();
        let mut again = model.begin(&context, budget);
        for _ in 0..budget {
            again = model.append(again, Some(2));
        }
        model.evaluate();
        let mut actual = Vec::new();
        model.log_probs(again, &[2, 1], &mut actual);
        assert_eq!(actual, expected);
        assert_eq!(model.extend_search(), budget + extra);
        for _ in 0..extra {
            again = model.append(again, Some(1));
        }
        model.evaluate();
        assert_eq!(again, tip);
        assert_eq!(model.evaluated(), count);
        model.clear();
        assert_eq!(model.limit, CAPACITY);
        assert!(model.prefixes.is_empty() && model.children.is_empty());
        assert!(model.hidden.data.iter().all(|&v| v == 0));
    }

    #[test]
    fn a_full_cache_reuses_context_and_evicts_only_one_leaf() {
        let mut model = tiny();
        let context = "甲".repeat(CONTEXT + 1);
        let budget = model.search_capacity();
        let root = model.begin(&context, budget);
        assert_eq!(model.evaluated(), CONTEXT + 1);
        assert!(model.can_reuse_scores(&format!("乙{context}")));
        assert!(!model.can_reuse_scores(&format!("{context}乙")));
        let mut state = root;
        for _ in 0..budget {
            state = model.append(state, Some(2));
        }
        model.evaluate();
        assert_eq!(model.evaluated(), CAPACITY);
        assert_eq!(model.begin(&context, 0), root);
        assert_eq!(model.evaluated(), CAPACITY);
        assert_eq!(model.begin(&context, 1), root);
        let next = model.append(root, Some(1));
        assert_eq!(state, next);
        model.evaluate();
        assert_eq!(model.evaluated(), CAPACITY + 1);
    }

    #[test]
    fn a_long_composition_reuses_its_tree_until_the_first_changed_branch() {
        let mut model = tiny();
        let context = "甲".repeat(CONTEXT);
        let budget = model.search_capacity();
        let root = model.begin(&context, budget);
        let mut branch = root;
        for _ in 1..budget {
            branch = model.append(branch, Some(2));
        }
        model.append(branch, Some(1));
        model.evaluate();
        assert_eq!(model.evaluated(), CAPACITY);
        let root = model.begin(&context, budget);
        let mut state = root;
        for _ in 1..budget {
            let next = model.append(state, Some(2));
            assert_eq!(model.append(state, Some(2)), next);
            state = next;
        }
        assert_eq!(branch, state);
        let new = model.append(branch, Some(2));
        model.evaluate();
        assert_eq!(model.evaluated(), CAPACITY + 1);
        assert!(!model.children.contains_key(&(branch, 1)));
        let mut scores = Vec::new();
        model.log_probs(new, &[1, 2], &mut scores);
        assert!(scores[1] > scores[0]);
    }

    fn with_attention() -> Llama {
        // A single layer with identity matrices makes the result depend on
        // the whole path. Wrongly reused key/value rows change the scores.
        let mut model = tiny();
        let identity = Matrix { offset: 0, cols: BLOCK, rows: BLOCK };
        model.layers.push(Layer {
            attn_norm: vec![1.; BLOCK],
            ffn_norm: vec![1.; BLOCK],
            query: identity,
            key: identity,
            value: identity,
            output: identity,
            gate: identity,
            up: identity,
            down: identity,
            keys: Vec::new(),
            values: Vec::new(),
        });
        model
    }

    #[test]
    fn only_grow_when_another_block_of_attention_rows_fits() {
        let mut model = with_attention();
        // Vary the reported shape without allocating a large model or
        // running the miniature matrices with incompatible dimensions.
        let ordinary = model.search_capacity();
        model.head_size = EXTRA_ATTENTION_BYTES / CAPACITY / size_of::<[f32; 2]>() + 2;
        assert_eq!(model.extend_search(), ordinary);
        assert_eq!(model.limit, CAPACITY);
        model.head_size -= 2;
        assert_eq!(model.extend_search(), ordinary + CAPACITY);
    }

    #[test]
    fn recycled_attention_rows_match_a_cold_search() {
        let mut model = with_attention();
        let branch = |model: &mut Llama, stem: Token| {
            let mut states = vec![model.begin("", 512)];
            states[0] = model.append(states[0], Some(stem));
            for _ in 0..8 {
                states = states
                    .into_iter()
                    .flat_map(|s| [model.append(s, Some(1)), model.append(s, Some(2))])
                    .collect();
            }
            model.evaluate();
            states
                .into_iter()
                .map(|s| {
                    let mut values = Vec::new();
                    model.log_probs(s, &[0, 1, 2], &mut values);
                    values
                })
                .collect::<Vec<_>>()
        };
        let expected = branch(&mut model, 1);
        assert_ne!(expected.first(), expected.last());
        branch(&mut model, 2);
        branch(&mut model, 0);
        assert_eq!(model.prefixes.len(), CAPACITY);
        let actual = branch(&mut model, 1);
        assert_eq!(actual, expected);
        assert_eq!(model.children.len(), CAPACITY - 1);
        for (&(parent, token), &child) in &model.children {
            let p = &model.prefixes[child as usize];
            assert_eq!(p.parent, Some(parent));
            assert_eq!(p.token, token);
            assert_eq!(p.position, model.prefixes[parent as usize].position + 1);
        }
        assert!(model.extend_search() > model.search_capacity());
        branch(&mut model, 2);
        assert!(model.prefixes.len() > CAPACITY);
        assert_eq!(branch(&mut model, 1), expected);
        model.clear();
        assert_eq!(model.limit, CAPACITY);
        let layer = &model.layers[0];
        assert!(layer.keys.iter().chain(&layer.values).all(|&v| v == 0.0));
    }

    #[test]
    fn a_sparse_cache_hit_leaves_room_for_the_entire_reservation() {
        let mut model = tiny();
        let budget = model.search_capacity();
        let root = model.begin("", budget);
        let mut state = root;
        for _ in 1..budget {
            state = model.append(state, Some(1));
        }
        // An unrelated branch occupies the last slot in the old search.
        let late = model.append(root, Some(2));
        model.evaluate();
        let root = model.begin("", budget);
        let mut state = model.append(root, Some(2));
        assert_eq!(state, late);
        for _ in 1..budget {
            state = model.append(state, Some(2));
        }
        model.evaluate();
        assert_eq!(model.prefixes.len(), CAPACITY);
        assert_eq!(model.prefixes[state as usize].position, budget as u32);
    }
}
