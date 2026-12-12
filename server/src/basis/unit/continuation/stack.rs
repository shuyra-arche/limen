//! Resident continuation records and their original stack supplies.

use core::{
    cell::UnsafeCell,
    ptr,
    sync::atomic::{AtomicU8, Ordering},
};

use core::ops::Range;
use {
    crate::basis::{
        nest::{DeckId, ViewId},
        unit::Error,
    },
    metal::processor::treaty::Continuation,
};

use metal::processor::treaty::stack::UNIT as STACK_BYTES;

pub(super) struct Storage {
    context: Continuation,
    funded_wait_reply: FundedWaitReply,
    call: UnsafeCell<[Option<super::call::Call>; super::call::POSITIONS]>,
    supplied: Option<Supply>,
}

enum Supply {
    Default(&'static metal::processor::treaty::Stack<STACK_BYTES>),
    Resident(Range<usize>),
    Mapped { range: Range<usize>, view: ViewId },
}

// Only the Unit holding the stack lease can use these bytes. Its actual
// Room occupancy and machine access must settle before reuse.
unsafe impl Sync for Storage {}

impl Storage {
    const fn new() -> Self {
        Self {
            context: Continuation::new(),
            funded_wait_reply: FundedWaitReply(AtomicU8::new(0)),
            call: UnsafeCell::new([const { None }; super::call::POSITIONS]),
            supplied: None,
        }
    }

    fn stack_range(&self) -> Range<usize> {
        match &self.supplied {
            Some(Supply::Default(stack)) => stack.range(),
            Some(Supply::Resident(range) | Supply::Mapped { range, .. }) => range.clone(),
            None => unreachable!("unfunded stack cannot enter the pool"),
        }
    }

    fn allows(&self, context: Option<DeckId>) -> bool {
        match self.supplied {
            Some(Supply::Mapped { view, .. }) => context == Some(view.context()),
            Some(_) => true,
            None => false,
        }
    }

    pub(in crate::basis) fn context(&self) -> &Continuation {
        &self.context
    }
}

/// Resident Kernel continuations. Each position requires one explicit stack.
/// The platform places this storage in the resident Kernel image.
pub struct Stacks<const N: usize = 2> {
    storage: [Storage; N],
    next: [Option<usize>; N],
}

impl<const N: usize> Stacks<N> {
    /// Construct an entirely resident pool from exclusive image materials.
    pub const fn resident(
        stacks: &'static mut [metal::processor::treaty::Stack<STACK_BYTES>; N],
    ) -> Self {
        let mut pool = Self::new();
        let mut i = 0;
        while i < N {
            pool.storage[i].supplied = Some(Supply::Default(&stacks[i]));
            i += 1;
        }
        pool
    }

    /// Supply a resident stack at a specific Unit pool position before
    /// establishment. Its exclusive storage then follows the ordinary stack
    /// lease through departure, retirement and reuse.
    pub fn supply<const BYTES: usize>(
        &mut self,
        index: usize,
        storage: &'static mut metal::processor::treaty::Stack<BYTES>,
    ) -> Result<(), &'static mut metal::processor::treaty::Stack<BYTES>> {
        let Some(slot) = self.storage.get_mut(index) else {
            return Err(storage);
        };
        if BYTES < STACK_BYTES || slot.supplied.is_some() {
            return Err(storage);
        }
        slot.supplied = Some(Supply::Resident(storage.range()));
        Ok(())
    }

    pub(crate) fn allows(&self, context: Option<DeckId>) -> bool {
        self.storage.iter().all(|slot| slot.allows(context))
    }

    pub const fn new() -> Self {
        Self {
            storage: [const { Storage::new() }; N],
            next: [None; N],
        }
    }
}

impl<const N: usize> Stacks<N> {
    /// The actual non-retiring native owner must have retained the checked
    /// View before passing it here. This is not a constructor from a VA.
    ///
    /// # Safety
    /// The exact original native owner is permanently retained and cannot
    /// edit or withdraw the writable view. Its entire extent is exclusive
    /// for stack use and reserved for the original Deck.
    pub(crate) unsafe fn supply_mapping(&mut self, view: ViewId, range: Range<usize>) -> bool {
        let Some(slot) = self.storage.first_mut() else {
            return false;
        };
        if slot.supplied.is_some() || range.len() < STACK_BYTES || !range.end.is_multiple_of(16) {
            return false;
        }
        slot.supplied = Some(Supply::Mapped { range, view });
        true
    }
}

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

/// The result of the original off-stack Fund deadline admission.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum FundedWaitOutcome {
    Accepted = 1,
    Capacity = 2,
    IdentityExhausted = 3,
}

/// One prepaid continuation reply. Only Unit's settlement path publishes;
/// the resumed continuation consumes the result exactly once.
pub(crate) struct FundedWaitReply(AtomicU8);

impl FundedWaitReply {
    pub(crate) fn take(&self) -> Option<FundedWaitOutcome> {
        match self.0.swap(0, Ordering::AcqRel) {
            0 => None,
            1 => Some(FundedWaitOutcome::Accepted),
            2 => Some(FundedWaitOutcome::Capacity),
            3 => Some(FundedWaitOutcome::IdentityExhausted),
            _ => unreachable!("original funded wait reply"),
        }
    }

    pub(super) fn publish(&self, outcome: FundedWaitOutcome) {
        assert_eq!(self.0.swap(outcome as u8, Ordering::Release), 0);
    }
}

pub(super) struct StackLease {
    index: usize,
    storage: &'static Storage,
}

impl StackLease {
    pub(super) fn call(&mut self) -> Result<&mut Option<super::call::Call>, Error> {
        // The nonduplicable lease and original Unit owner protect the
        // prepaid return field. Its address does not depend on stack frames
        // copied during Room admission or Unit construction.
        unsafe { &mut *self.storage.call.get() }
            .first_mut()
            .ok_or(Error::Capacity)
    }

    pub(super) fn funded_wait_reply(&self) -> &'static FundedWaitReply {
        &self.storage.funded_wait_reply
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

    pub(super) fn claim(&mut self, context: Option<DeckId>) -> Result<StackLease, Error> {
        // A private stack at the head cannot prevent another Deck
        // from claiming a compatible continuation farther down the list.
        let mut previous: Option<usize> = None;
        let mut index = self.free.ok_or(Error::Capacity)?;
        while !self.supply[index].allows(context) {
            previous = Some(index);
            index = self.next[index].ok_or(Error::Custody)?;
        }
        let storage = &self.supply[index];
        storage.funded_wait_reply.0.store(0, Ordering::Relaxed);
        // An available slot has no other continuation owner or machine user.
        if !unsafe {
            storage
                .context()
                .try_prepare(storage.stack_range().end, self.start)
        } {
            return Err(Error::Custody);
        }
        let successor = self.next[index].take();
        if let Some(previous) = previous {
            self.next[previous] = successor;
        } else {
            self.free = successor;
        }
        Ok(StackLease { index, storage })
    }

    /// The former Unit must have settled every use and forbidden future entry.
    pub(super) unsafe fn release(&mut self, lease: StackLease) {
        let lease = {
            let mut lease = lease;
            if let Ok(slot) = lease.call() {
                assert!(slot.is_none(), "original Call is still retained");
            }
            lease
        };
        assert!(ptr::eq(&self.supply[lease.index], lease.storage));
        unsafe { lease.context().retire() };
        self.next[lease.index] = self.free;
        self.free = Some(lease.index);
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/unit/funded_reply.rs"]
mod tests;
