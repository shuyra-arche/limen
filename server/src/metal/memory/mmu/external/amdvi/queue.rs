//! Resident AMD-Vi command ring and device-visible completion storage.

use core::cell::UnsafeCell;

#[repr(C, align(4096))]
pub struct Queue([[u64; 2]; 256]);

impl Queue {
    pub const EMPTY: Self = Self([[0; 2]; 256]);

    /// Append the original native command to the exclusively owned producer.
    /// The caller has established space by settling the previous batch.
    pub(super) fn push(&mut self, tail: &mut usize, words: [u64; 2]) {
        self.0[*tail] = words;
        *tail = (*tail + 1) % self.0.len();
    }
}

#[repr(C, align(8))]
pub struct Completion(pub(super) UnsafeCell<u64>);

impl Completion {
    pub const fn zeroed() -> Self {
        Self(UnsafeCell::new(0))
    }

    pub(super) fn clear(&mut self) {
        unsafe { self.0.get().write_volatile(0) };
    }

    pub(super) fn observe(&self) -> u64 {
        unsafe { self.0.get().read_volatile() }
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/metal/memory/mmu/x86_64/external/amdvi/queue.rs"]
mod tests;
