//! Explicit local terminal storage for an already installed supervisor entry.

use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use crate::{
    memory::mmu::internal::riscv64::context::Context,
    processor::{executor::local, treaty::Stack},
};

use crate::processor::treaty::stack::PANIC as BYTES;
const UNSUPPLIED: u8 = 0;
const AVAILABLE: u8 = 1;
const PANICKING: u8 = 2;

/// Stack storage supplied and retained by one installed Runtime's owner.
/// It is neither an ordinary stack nor the system Emergency stack.
#[repr(C)]
pub struct PanicStack {
    storage: Stack<BYTES>,
    state: AtomicU8,
}

impl PanicStack {
    pub const fn new() -> Self {
        Self {
            storage: Stack::new(),
            state: AtomicU8::new(UNSUPPLIED),
        }
    }

    pub fn range(&self) -> core::ops::Range<usize> {
        self.storage.range()
    }
}

impl Default for PanicStack {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct Binding {
    stack: &'static PanicStack,
    root: AtomicU64,
}

impl Binding {
    pub(super) const fn new(stack: &'static PanicStack) -> Self {
        Self {
            stack,
            root: AtomicU64::new(0),
        }
    }

    pub(super) fn admit(&self) -> bool {
        let Some(root) = Context::current() else {
            return false;
        };
        if self
            .stack
            .state
            .compare_exchange(UNSUPPLIED, AVAILABLE, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        // The enclosing Runtime is still exclusively installing. No vector
        // can select this binding until the native and Executor publication.
        self.root.store(root.bits(), Ordering::Relaxed);
        true
    }

    fn claim(&self) -> Option<usize> {
        if Context::current()?.bits() != self.root.load(Ordering::Relaxed) {
            return None;
        }
        self.stack
            .state
            .compare_exchange(AVAILABLE, PANICKING, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(self.stack.storage.top())
    }
}

/// Called only from the already captured, trusted supervisor trap frame.
/// A zero result leaves the original Emergency handling unchanged.
pub(super) extern "C" fn select() -> usize {
    local::interrupt_local()
        .and_then(|(_, runtime)| runtime.material.panic.as_ref()?.claim())
        .unwrap_or(0)
}
