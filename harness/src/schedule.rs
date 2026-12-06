//! A fixed pool of worker threads over a list of jobs.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

/// Runs `work` on every job, on up to `workers` threads, and returns the
/// results in the order of the jobs.
///
/// `each` is called on the calling thread as each result arrives. When it
/// returns `false` no further jobs are started, and the jobs that never ran
/// have no result.
pub fn schedule<J, R, W, E>(jobs: &[J], workers: usize, work: W, mut each: E) -> Vec<Option<R>>
where
    J: Sync,
    R: Send,
    W: Fn(&J) -> R + Sync,
    E: FnMut(usize, &R) -> bool,
{
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let mut results: Vec<Option<R>> = jobs.iter().map(|_| None).collect();
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        let (next, stop, work) = (&next, &stop, &work);
        for _ in 0..workers.clamp(1, jobs.len().max(1)) {
            let sender = sender.clone();
            scope.spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(job) = jobs.get(index) else {
                        break;
                    };
                    let _ = sender.send((index, work(job)));
                }
            });
        }
        drop(sender);
        for (index, result) in receiver {
            if !each(index, &result) {
                stop.store(true, Ordering::Relaxed);
            }
            results[index] = Some(result);
        }
    });
    results
}

/// The number of worker threads to use when none is asked for.
pub fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}
