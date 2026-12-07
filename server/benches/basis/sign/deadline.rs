//! Evidence-only projection of the actual Sign-owned local deadline index.
//! This is not a timer/Room deadline service and cannot issue a physical expiry.

use crate::{
    basis::sign::{DeadlineId, Sign},
    metal::chrono::treaty::Clock,
};
use core::hint::black_box;

pub struct DeadlineProbe<'clock> {
    sign: Sign<'clock, 32, u8>,
    held: [Option<DeadlineId>; 31],
    lower: u64,
}

impl<'clock> DeadlineProbe<'clock> {
    pub fn new(clock: &'clock Clock) -> Self {
        Self {
            sign: Sign::new(clock),
            held: [None; 31],
            lower: clock.sample().unwrap().count(),
        }
    }

    pub fn fill(&mut self, count: usize) {
        let held = &mut self.held;
        let lower = self.lower;
        self.sign
            .deadlines
            .acquire(|index| {
                for (n, original) in held.iter_mut().take(count).enumerate() {
                    assert!(original.is_none());
                    *original = Some(
                        index
                            .arm(n as u8, lower.checked_add(1000 + n as u64).unwrap())
                            .unwrap(),
                    );
                }
            })
            .unwrap();
    }

    pub fn pair(&self, due: bool) {
        self.sign
            .deadlines
            .acquire(|index| {
                let original = index.arm(31, black_box(self.lower)).unwrap();
                if due {
                    assert_eq!(index.discover_due(self.lower, 1), 1);
                    assert_eq!(index.due(), Some((original, 31, self.lower)));
                    index.retire_due(original, 31).unwrap();
                } else {
                    index.withdraw(black_box(original), 31).unwrap();
                }
            })
            .unwrap();
    }

    pub fn clear(&mut self) {
        let held = &mut self.held;
        self.sign
            .deadlines
            .acquire(|index| {
                for (n, original) in held.iter_mut().enumerate() {
                    if let Some(id) = original.take() {
                        index.withdraw(id, n as u8).unwrap();
                    }
                }
                assert_eq!(index.earliest(), None);
                assert_eq!(index.due(), None);
            })
            .unwrap();
    }
}
