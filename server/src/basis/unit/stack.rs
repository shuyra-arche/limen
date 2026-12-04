//! Resident continuation storage supplied by the trusted platform.

use core::{cell::UnsafeCell, mem::MaybeUninit, ptr};

use crate::metal::processor::treaty::Continuation;

const STACK_BYTES: usize = 16 * 1024;

#[repr(align(16))]
struct Stack(UnsafeCell<[MaybeUninit<u8>; STACK_BYTES]>);

pub(super) struct Storage {
    stack: Stack,
    context: Continuation,
    funded_wait_accepted: core::sync::atomic::AtomicBool,
    supplied_range: Option<core::ops::Range<usize>>,
}

// Only the Unit holding the stack lease can use these bytes. Its actual
// Room occupancy and machine access must settle before reuse.
unsafe impl Sync for Storage {}

impl Storage {
    #[cfg(limen_target)]
    const fn new() -> Self {
        Self {
            stack: Stack(UnsafeCell::new([MaybeUninit::uninit(); STACK_BYTES])),
            context: Continuation::new(),
            funded_wait_accepted: core::sync::atomic::AtomicBool::new(false),
            supplied_range: None,
        }
    }

    fn stack_range(&self) -> core::ops::Range<usize> {
        self.supplied_range.clone().unwrap_or_else(|| {
            let start = self.stack.0.get().cast::<u8>().addr();
            start..start + STACK_BYTES
        })
    }

    pub(in crate::basis) fn context(&self) -> &Continuation {
        &self.context
    }
}

/// Resident Kernel continuations, each with a private 16 KiB default stack.
/// The platform places this storage in the resident Kernel image.
pub struct Stacks<const N: usize = 2> {
    storage: [Storage; N],
    next: [Option<usize>; N],
}

#[cfg(limen_target)]
impl<const N: usize> Stacks<N> {
    /// Pay for a larger resident stack at a specific Unit pool position before
    /// establishment. Its exclusive storage then follows the ordinary stack
    /// lease through departure, retirement and reuse.
    pub fn supply<const BYTES: usize>(
        &mut self,
        index: usize,
        storage: &'static mut crate::metal::processor::treaty::Stack<BYTES>,
    ) -> Result<(), &'static mut crate::metal::processor::treaty::Stack<BYTES>> {
        let Some(slot) = self.storage.get_mut(index) else {
            return Err(storage);
        };
        if BYTES < STACK_BYTES || slot.supplied_range.is_some() {
            return Err(storage);
        }
        slot.supplied_range = Some(storage.range());
        Ok(())
    }

    pub const fn new() -> Self {
        Self {
            storage: [const { Storage::new() }; N],
            next: [None; N],
        }
    }
}

#[cfg(limen_target)]
impl<const N: usize> Default for Stacks<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The Unit owner keeps its leased continuations independent of End records.
pub struct StackPool {
    supply: &'static [Storage],
    next: &'static mut [Option<usize>],
    free: Option<usize>,
    start: extern "C" fn(*const ()) -> !,
}

pub(super) struct StackLease {
    index: usize,
    storage: &'static Storage,
}

impl StackLease {
    pub(super) fn funded_wait_reply(&self) -> &'static core::sync::atomic::AtomicBool {
        &self.storage.funded_wait_accepted
    }

    pub(super) fn range(&self) -> core::ops::Range<usize> {
        self.storage.stack_range()
    }

    pub(super) fn context(&self) -> &'static Continuation {
        self.storage.context()
    }
}

impl StackPool {
    pub(super) fn new<const N: usize>(
        stacks: &'static mut Stacks<N>,
        start: extern "C" fn(*const ()) -> !,
    ) -> Self {
        let mut free = None;
        for (index, next) in stacks.next.iter_mut().enumerate().rev() {
            *next = free;
            free = Some(index);
        }
        Self {
            supply: &stacks.storage,
            next: &mut stacks.next,
            free,
            start,
        }
    }

    pub(super) fn claim(&mut self) -> Option<StackLease> {
        let index = self.free?;
        let storage = &self.supply[index];
        // An available slot has no other continuation owner or machine user.
        unsafe {
            storage
                .context()
                .prepare(storage.stack_range().end, self.start)
        };
        self.free = self.next[index].take();
        Some(StackLease { index, storage })
    }

    /// The former Unit must have settled every use and forbidden future entry.
    pub(super) unsafe fn release(&mut self, lease: StackLease) {
        assert!(ptr::eq(&self.supply[lease.index], lease.storage));
        unsafe { lease.context().retire() };
        self.next[lease.index] = self.free;
        self.free = Some(lease.index);
    }
}
