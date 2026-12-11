//! Publication of privately initialized Normal RAM for later instruction fetch.

use core::mem::MaybeUninit;
use metal::memory::cache::PublicationSet;

unsafe extern "Rust" {
    static LIMEN_CACHE_PUBLICATION: PublicationSet;
}

pub(in crate::metal::memory) fn publication() -> &'static PublicationSet {
    unsafe { &LIMEN_CACHE_PUBLICATION }
}

pub(crate) fn publish_image(bytes: &[MaybeUninit<u8>]) {
    unsafe { publication().instructions(bytes.as_ptr().cast(), bytes.len()) };
}
