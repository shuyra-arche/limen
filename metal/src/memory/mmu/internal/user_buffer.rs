//! Native access to the data of an already qualified User mapping.

use crate::memory::mmu::treaty::Context;

use super::{Native, Usage};
use crate::{
    memory::mmu::{table::TableError, treaty::TableMaterial},
    model::{InternalAddress, PhysicalRange},
};

/// Only a native owner with a real copy path may accept User words.
/// Unavailable owners decline before any memory access.
pub(super) trait UserBuffer {
    const SUPPORTED: bool = false;
    /// Initial words require an immutable, owned page. A provider that
    /// accepts a single active View need not support this appointment.
    fn appoint<const N: usize, M: TableMaterial>(
        _: &Usage<'_, '_, M>,
        _: (InternalAddress, PhysicalRange),
        _: bool,
        _: M::Mode,
    ) -> Result<usize, TableError<M::Error>> {
        Err(TableError::Scope)
    }

    /// # Safety
    /// The exact appointment and its current installation are retained.
    /// The provider must recheck its local copy profile before touching RAM.
    unsafe fn read_initial<const N: usize>(_: usize) -> Option<[u64; N]> {
        None
    }
    /// # Safety
    /// The caller retains the original writable output and the provider
    /// must recheck its local copy profile before any write.
    unsafe fn write_initial(_: usize, _: &[u64]) -> bool {
        false
    }

    fn accepts_word(_: u64) -> bool {
        false
    }
    unsafe fn copy_word(_: Context, _: u64, _: Option<u64>) -> Option<u64> {
        None
    }
}

// These native translation scopes do not provide a UserBuffer copy path.
// The portable Unavailable implementation remains with that owner.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
impl UserBuffer for super::control::Domain {}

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
