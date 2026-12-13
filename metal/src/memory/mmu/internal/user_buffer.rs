//! Native access to the data of an already qualified User mapping.

use crate::memory::mmu::treaty::Context;

use super::Native;

/// Only a native owner with a real copy path may accept User words.
/// Unavailable owners decline before any memory access.
pub(super) trait UserBuffer {
    const SUPPORTED: bool = false;
    fn accepts_word(_: u64) -> bool {
        false
    }
    unsafe fn copy_word(_: Context, _: u64, _: Option<u64>) -> Option<u64> {
        None
    }
}

pub const fn supports_user_buffer() -> bool {
    Native::SUPPORTED
}

pub fn user_buffer_word(address: u64) -> bool {
    Native::accepts_word(address)
}

/// # Safety
/// The caller keeps the exact active User mapping, its continuous ordinary
/// data access and backing protected in this native context through the copy.
pub unsafe fn copy_view_word(context: Context, address: u64, write: Option<u64>) -> Option<u64> {
    unsafe { Native::copy_word(context, address, write) }
}
