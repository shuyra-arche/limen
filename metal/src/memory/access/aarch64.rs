//! Publication of privately initialized Normal RAM for later instruction fetch.

use crate::memory::cache::PublicationSet;
use core::mem::MaybeUninit;

unsafe extern "Rust" {
    static LIMEN_CACHE_PUBLICATION: PublicationSet;
}

pub fn publication() -> &'static PublicationSet {
    unsafe { &LIMEN_CACHE_PUBLICATION }
}

pub fn publish_image(bytes: &[MaybeUninit<u8>]) {
    unsafe { publication().instructions(bytes.as_ptr().cast(), bytes.len()) };
}
