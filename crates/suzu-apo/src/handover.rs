//! Hands the newest value from one thread to another. Neither side ever waits,
//! so the audio thread can be one of them.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Set on `middle` when the value there has not been taken yet.
const NEW: usize = 4;

/// Three places: one belongs to each side, and they swap theirs for the middle.
struct Shared<T> {
    places: [UnsafeCell<T>; 3],
    middle: AtomicUsize,
}

// SAFETY: the three place numbers are always in different hands: the sender's,
// the receiver's and `middle`. So each place is used by one thread at a time,
// and the swaps order their accesses.
unsafe impl<T: Send> Sync for Shared<T> {}

pub struct Sender<T> {
    shared: Arc<Shared<T>>,
    mine: usize,
}

pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
    mine: usize,
}

/// `T` is `Copy`, so that nothing is ever freed on the receiving side.
pub fn handover<T: Copy + Send>(filler: T) -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Shared {
        places: [filler; 3].map(UnsafeCell::new),
        middle: AtomicUsize::new(1),
    });
    let sender = Sender {
        shared: shared.clone(),
        mine: 0,
    };
    (sender, Receiver { shared, mine: 2 })
}

impl<T: Copy> Sender<T> {
    /// Replaces a value that was not taken yet.
    pub fn send(&mut self, value: T) {
        // SAFETY: this place is the sender's alone until the swap.
        unsafe { *self.shared.places[self.mine].get() = value };
        let old = self.shared.middle.swap(self.mine | NEW, Ordering::AcqRel);
        self.mine = old & !NEW;
    }
}

impl<T: Copy> Receiver<T> {
    /// The newest value, once.
    pub fn take(&mut self) -> Option<T> {
        if self.shared.middle.load(Ordering::Relaxed) & NEW == 0 {
            return None;
        }
        let old = self.shared.middle.swap(self.mine, Ordering::AcqRel);
        self.mine = old & !NEW;
        // SAFETY: this place is the receiver's alone since the swap.
        Some(unsafe { *self.shared.places[self.mine].get() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_newest_arrives_and_only_once() {
        let (mut sender, mut receiver) = handover(0);
        assert_eq!(receiver.take(), None);
        for value in 1..=5 {
            sender.send(value);
        }
        assert_eq!((receiver.take(), receiver.take()), (Some(5), None));
        sender.send(6);
        assert_eq!((receiver.take(), receiver.take()), (Some(6), None));
    }

    #[test]
    fn values_are_never_mixed_or_out_of_order() {
        const LAST: u64 = 300_000;
        let (mut sender, mut receiver) = handover([0_u64; 64]);
        std::thread::scope(|scope| {
            scope.spawn(move || (1..=LAST).for_each(|n| sender.send([n; 64])));
            let mut last = 0;
            while last < LAST {
                if let Some(value) = receiver.take() {
                    assert!(value.iter().all(|&n| n == value[0]), "torn");
                    assert!(value[0] > last, "{} after {last}", value[0]);
                    last = value[0];
                }
            }
        });
    }
}
