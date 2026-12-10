//! Local wire identity values. A nonzero word does not prove existence or
//! authority; only the original binding and namespace may interpret it.

use core::num::NonZeroU64;

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Handle(NonZeroU64);

impl Handle {
    pub const fn from_word(word: u64) -> Option<Self> {
        match NonZeroU64::new(word) {
            Some(word) => Some(Self(word)),
            None => None,
        }
    }

    pub const fn word(self) -> u64 {
        self.0.get()
    }
}
