//! Analysis work that waits on the disk, done side by side. Each answer is handed back on the calling thread as
//! soon as it is ready, so the caller keeps its `&mut` state and its messages flow while the rest still runs.

use rayon::prelude::*;
use std::sync::mpsc;

/// Runs `work` on every item with the thread pool and calls `each` on this thread with every answer, in the order
/// they finish. A panic in `work` reaches the caller once the others are done, as it would have in a plain loop.
pub(crate) fn each_ready<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync, mut each: impl FnMut(&T, R)) {
    let (tx, rx) = mpsc::channel();
    let work = &work;
    std::thread::scope(|scope| {
        scope.spawn(move || {
            items.par_iter().enumerate().for_each_with(tx, |tx, (index, item)| {
                let _ = tx.send((index, work(item)));
            });
        });
        for (index, answer) in rx {
            each(&items[index], answer);
        }
    });
}

/// `check` on every item with the thread pool, answers in the items' order. An item reached after `cancel` gets
/// `None`, as a plain loop would have stopped before it.
pub(crate) fn checked_in_order<T: Sync, R: Send>(
    items: &[T],
    cancel: &std::sync::atomic::AtomicBool,
    check: impl Fn(&T) -> R + Sync,
) -> Vec<Option<R>> {
    items
        .par_iter()
        .map(|item| (!cancel.load(std::sync::atomic::Ordering::Relaxed)).then(|| check(item)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn every_item_is_answered_once_on_the_calling_thread() {
        let items: Vec<u32> = (0..500).collect();
        let caller = std::thread::current().id();
        let mut seen = Vec::new();
        each_ready(&items, |n| n * 2, |n, doubled| {
            assert_eq!(std::thread::current().id(), caller);
            assert_eq!(doubled, n * 2);
            seen.push(*n);
        });
        seen.sort_unstable();
        assert_eq!(seen, items);
    }

    #[test]
    fn checks_come_back_in_order_and_stop_at_cancel() {
        let items: Vec<u32> = (0..300).collect();
        assert_eq!(
            checked_in_order(&items, &AtomicBool::new(false), |n| n + 1),
            items.iter().map(|n| Some(n + 1)).collect::<Vec<_>>()
        );
        assert!(checked_in_order(&items, &AtomicBool::new(true), |n| n + 1).iter().all(Option::is_none));
    }
}
