//! Permanent native runtime stack and admitted source range.

use core::{cell::UnsafeCell, mem::offset_of, ops::Range, ptr};

use crate::metal::processor::{
    execution::runtime::{Entry, RuntimeTrap},
    treaty::Stack,
};

use super::user::Window;

const STACK_BYTES: usize = 16 * 1024;

/// The actual supervisor sources admitted by the installed receiver.
#[derive(Clone, Copy)]
pub enum Sources {
    Software,
    Timer,
    Both,
    All,
}

impl Sources {
    pub(super) const fn software(self) -> bool {
        matches!(self, Self::Software | Self::Both | Self::All)
    }

    pub(super) const fn timer(self) -> bool {
        matches!(self, Self::Timer | Self::Both | Self::All)
    }

    pub(super) const fn external(self) -> bool {
        matches!(self, Self::All)
    }
}

/// Permanent supervisor trap stack and its original configured sources.
#[repr(C)]
pub(in crate::metal::processor::execution) struct Material {
    pub(super) stack: Stack<STACK_BYTES>,
    resident: UnsafeCell<usize>,
    user: UnsafeCell<*mut Window>,
    pub(super) sources: Sources,
}

// The native capture reads this word from the installed stack top. The
// word is outside all stack frames and is immutable once the vector is live.
const _: () = assert!(offset_of!(Material, resident) == STACK_BYTES);

// RuntimeInstallation claims the material once; only that owner writes the
// entrance word, before it can be reached by a native capture. The local
// User slot is only accessed by that masked hart or its saved entry.
unsafe impl Sync for Material {}

impl Material {
    pub(super) fn active_user(&self) -> *mut *mut Window {
        self.user.get()
    }

    pub(super) unsafe fn bind_resident(&self, address: usize) {
        unsafe { self.resident.get().write(address) };
    }
}

impl RuntimeTrap {
    pub const fn new(entry: Entry, sources: Sources) -> Self {
        Self::from_material(
            Material {
                stack: Stack::new(),
                resident: UnsafeCell::new(0),
                user: UnsafeCell::new(ptr::null_mut()),
                sources,
            },
            entry,
        )
    }

    pub(in crate::metal::processor) fn stack(&self) -> Range<usize> {
        self.material.stack.range()
    }
}
