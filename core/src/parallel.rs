//! Many small reads of the disk at once.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// The most threads that read at once.
const READERS: usize = 8;

/// Fewer items than this are read before a thread has started.
const FEW: usize = 16;

/// What `read` makes of each of `items`, in their order.
pub(crate) fn each<T: Sync, R: Send>(items: &[T], read: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let readers = match items.len() < FEW {
        true => 1,
        false => thread::available_parallelism().map_or(1, usize::from),
    };
    let next = AtomicUsize::new(0);
    // One after another and not in equal parts, since one item can take as long as many.
    let some = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(at) else {
                return done;
            };
            done.push((at, read(item)));
        }
    };
    let mut done = thread::scope(|scope| {
        let others: Vec<_> = (1..readers.min(READERS))
            .map(|_| scope.spawn(some))
            .collect();
        let mut done = some();
        for other in others {
            done.extend(
                other
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            );
        }
        done
    });
    done.sort_unstable_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, made)| made).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_made_is_in_the_order_of_the_items() {
        for count in [0, 1, FEW - 1, FEW, 1_000] {
            let items: Vec<usize> = (0..count).collect();
            let doubled: Vec<usize> = items.iter().map(|item| item * 2).collect();
            assert_eq!(each(&items, |item| item * 2), doubled);
        }
    }
}
