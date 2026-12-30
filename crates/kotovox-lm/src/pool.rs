//! A tiny fork-join pool. Workers spin briefly between the many short jobs of one keystroke,
//! then sleep, so an idle input method uses no CPU at all.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

type Job = *const (dyn Fn(usize) + Sync);

struct Shared {
    epoch: AtomicUsize,
    // A bit stays set until a worker or the caller takes that range.
    available: AtomicUsize,
    pending: AtomicUsize,
    stop: AtomicBool,
    failed: AtomicBool,
    job: std::cell::UnsafeCell<Option<Job>>,
    asleep: Vec<AtomicBool>,
}
// SAFETY: only run writes job, while pending == 0. The release store to
// available publishes both job and pending. A successful acquire claim
// pins the current job until its owner's release decrement. A worker that
// missed one or more epochs can only claim work for the current job.
unsafe impl Sync for Shared {}
// SAFETY: the borrowed closure is Sync and the caller joins all claims before returning.
unsafe impl Send for Shared {}

pub struct Pool {
    shared: Arc<Shared>,
    threads: Vec<Thread>,
    handles: Vec<JoinHandle<()>>,
}

const SPIN: Duration = Duration::from_micros(150);

impl Pool {
    pub fn new(size: usize) -> Self {
        let helpers = size.clamp(1, usize::BITS as usize) - 1;
        let shared = Arc::new(Shared {
            epoch: AtomicUsize::new(0),
            available: AtomicUsize::new(0),
            pending: AtomicUsize::new(0),
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            job: std::cell::UnsafeCell::new(None),
            asleep: (0..helpers).map(|_| AtomicBool::new(false)).collect(),
        });
        // Under a thread quota keep the workers that started. The caller always
        // participates, so even a zero-helper pool can perform inference.
        let handles: Vec<_> = (0..helpers)
            .map_while(|i| {
                let shared = shared.clone();
                thread::Builder::new().name(format!("kotovox-lm-{i}")).spawn(move || worker(&shared, i)).ok()
            })
            .collect();
        let threads = handles.iter().map(|h| h.thread().clone()).collect();
        Self { shared, threads, handles }
    }

    pub fn size(&self) -> usize {
        self.threads.len() + 1
    }

    /// Runs `job(i)` once for each `i` in `0..size()` and returns when all have finished.
    pub fn run(&mut self, job: &(dyn Fn(usize) + Sync)) {
        if self.threads.is_empty() {
            return job(0);
        }
        let s = &*self.shared;
        // SAFETY: only the lifetime is erased. This function does not return before every worker
        // has finished with the reference. `&mut self` rules out a second concurrent `run`.
        unsafe {
            *s.job.get() = Some(std::mem::transmute::<
                *const (dyn Fn(usize) + Sync + '_),
                *const (dyn Fn(usize) + Sync + 'static),
            >(job));
        }
        s.pending.store(self.threads.len(), Ordering::Relaxed);
        s.available.store((1 << self.threads.len()) - 1, Ordering::Release);
        s.epoch.fetch_add(1, Ordering::SeqCst);
        for (thread, asleep) in self.threads.iter().zip(&s.asleep) {
            if asleep.load(Ordering::SeqCst) {
                thread.unpark();
            }
        }
        let own = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(0)));
        // A helper descheduled before starting its share can otherwise
        // hold up each of the dozens of small matrix products per key.
        help(s, None);
        let mut spins = 0u32;
        while s.pending.load(Ordering::Acquire) != 0 {
            spins = spins.saturating_add(1);
            if spins < 2_000 { std::hint::spin_loop() } else { thread::yield_now() }
        }
        let failed = s.failed.swap(false, Ordering::Relaxed);
        if let Err(err) = own {
            std::panic::resume_unwind(err);
        }
        if failed {
            panic!("inference worker failed");
        }
    }
}

fn worker(s: &Shared, index: usize) {
    let mut seen = 0;
    loop {
        let start = Instant::now();
        let mut spins = 0u32;
        while s.epoch.load(Ordering::Acquire) == seen {
            spins = spins.wrapping_add(1);
            if !spins.is_multiple_of(64) || start.elapsed() < SPIN {
                std::hint::spin_loop();
                continue;
            }
            s.asleep[index].store(true, Ordering::SeqCst);
            while s.epoch.load(Ordering::SeqCst) == seen {
                thread::park();
            }
            s.asleep[index].store(false, Ordering::Relaxed);
        }
        seen = s.epoch.load(Ordering::Acquire);
        if s.stop.load(Ordering::Acquire) {
            return;
        }
        help(s, Some(index));
    }
}

/// Try our usual range first to keep its weights hot. Then share the
/// outstanding ranges of any helpers still waiting to be scheduled.
fn help(s: &Shared, preferred: Option<usize>) {
    let mut bit = preferred.map_or(0, |index| 1 << index);
    loop {
        if bit != 0 && s.available.fetch_and(!bit, Ordering::Acquire) & bit != 0 {
            let index = bit.trailing_zeros() as usize;
            // SAFETY: this index was removed from available exactly once. The
            // closure cannot be replaced or dropped until our final decrement.
            let job = unsafe { &*(*s.job.get()).expect("job is set before publication") };
            if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(index + 1))) {
                s.failed.store(true, Ordering::Relaxed);
                // Even a panicking payload destructor must not unwind past
                // a live borrowed job or strand the caller waiting for us.
                if let Err(nested) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(payload)))
                {
                    std::mem::forget(nested);
                }
            }
            s.pending.fetch_sub(1, Ordering::Release);
        }
        let available = s.available.load(Ordering::Relaxed);
        if available == 0 {
            return;
        }
        bit = available & available.wrapping_neg();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.shared.epoch.fetch_add(1, Ordering::SeqCst);
        for t in &self.threads {
            t.unpark();
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unscheduled_worker_never_blocks_the_caller() {
        // Add a logical range with no supporting OS thread.
        let mut pool = Pool::new(1);
        pool.threads.push(thread::current());
        let seen = AtomicUsize::new(0);
        for _ in 0..64 {
            pool.run(&|index| {
                assert_eq!(seen.fetch_add(1, Ordering::Relaxed), index);
            });
            assert_eq!(seen.swap(0, Ordering::Relaxed), 2);
        }
    }

    #[test]
    fn a_failed_stolen_range_cannot_strand_other_borrowed_work() {
        struct BadDrop;
        impl Drop for BadDrop {
            fn drop(&mut self) {
                panic!("second failure");
            }
        }

        // Neither helper is available, so the caller must finish both.
        let mut pool = Pool::new(1);
        pool.threads.extend([thread::current(), thread::current()]);
        let ran = AtomicBool::new(false);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.run(&|index| match index {
                1 => std::panic::panic_any(BadDrop),
                2 => ran.store(true, Ordering::Relaxed),
                _ => {}
            });
        }));
        assert!(result.is_err() && ran.into_inner());
        assert_eq!(pool.shared.pending.load(Ordering::Acquire), 0);
        pool.run(&|_| {});
    }

    #[test]
    fn failed_jobs_finish_before_reuse() {
        let mut pool = Pool::new(3);
        let size = pool.size();
        for failing in [0, size - 1] {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pool.run(&|i| assert_ne!(i, failing));
            }));
            assert!(result.is_err());
            let hits = AtomicUsize::new(0);
            pool.run(&|_| {
                hits.fetch_add(1, Ordering::Relaxed);
            });
            assert_eq!(hits.into_inner(), size);
        }
    }

    #[test]
    fn every_index_runs_once_even_after_sleeping() {
        let mut pool = Pool::new(4);
        for round in 0..200 {
            let hits: Vec<_> = (0..pool.size()).map(|_| AtomicUsize::new(0)).collect();
            pool.run(&|i| {
                hits[i].fetch_add(1, Ordering::Relaxed);
            });
            assert!(hits.iter().all(|h| h.load(Ordering::Relaxed) == 1));
            if round % 50 == 0 {
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}
