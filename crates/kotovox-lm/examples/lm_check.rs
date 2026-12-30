//! `lm_check MODEL THREADS TEXT...`: prints the total log probability of each text, then the time
//! for a batch of eight prefixes. Used to compare with other GGUF runtimes.

use kotovox_core::lm::LanguageModel;
use std::time::Instant;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut lm = kotovox_lm::Llama::load(args[0].as_ref(), args[1].parse()?)?;
    let mut out = Vec::new();
    for text in &args[2..] {
        let mut state = lm.begin("", text.chars().count());
        let mut total = 0.0;
        for c in text.chars() {
            let token = lm.token(&c.to_string()).ok_or("unknown character")?;
            lm.log_probs(state, &[token], &mut out);
            total += f64::from(out[0]);
            state = lm.append(state, Some(token));
            lm.evaluate();
        }
        println!("{total:.4}\t{text}");
    }
    for width in [1usize, 4, 8] {
        let mut times = Vec::new();
        for round in 0..60u32 {
            lm.clear();
            let root = lm.begin("我在用 niri 和 fish", 200);
            let mut beam = vec![root; width];
            for step in 0..8 {
                for (i, s) in beam.iter_mut().enumerate() {
                    *s = lm.append(*s, Some(500 + round + step * 31 + i as u32 * 7));
                }
                let start = Instant::now();
                lm.evaluate();
                times.push(start.elapsed().as_secs_f64() * 1e3);
            }
        }
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times[(times.len() as f64 * q) as usize];
        println!("batch {width}: p50 {:.2} ms, p95 {:.2} ms", at(0.5), at(0.95));
    }
    Ok(())
}
