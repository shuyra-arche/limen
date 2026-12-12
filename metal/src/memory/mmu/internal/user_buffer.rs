//! Native access to the data of an already qualified User mapping.

use crate::memory::mmu::treaty::Context;

pub const fn supports_user_buffer() -> bool {
    cfg!(limen_handoff = "sbi")
}

pub fn user_buffer_word(address: u64) -> bool {
    #[cfg(limen_handoff = "sbi")]
    {
        address != 0 && address < 1 << 38 && address.is_multiple_of(8)
    }
    #[cfg(not(limen_handoff = "sbi"))]
    {
        let _ = address;
        false
    }
}

/// # Safety
/// The caller keeps the exact active User mapping, its continuous ordinary
/// data access and backing protected in this native context through the copy.
pub unsafe fn copy_view_word(context: Context, address: u64, write: Option<u64>) -> Option<u64> {
    #[cfg(limen_handoff = "sbi")]
    {
        unsafe { super::riscv64::user::words::copy_view_word(context, address, write) }
    }
    #[cfg(not(limen_handoff = "sbi"))]
    {
        let _ = (context, address, write);
        None
    }
}
