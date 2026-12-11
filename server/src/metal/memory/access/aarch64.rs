//! Publication of privately initialized Normal RAM for later instruction fetch.

use core::mem::MaybeUninit;

pub(crate) fn publish_image(bytes: &[MaybeUninit<u8>]) {
    unsafe { metal_aarch64::cache::clean_to_unification(bytes.as_ptr().cast(), bytes.len()) };
}
