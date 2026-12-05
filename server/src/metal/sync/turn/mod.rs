use core::{
    any::Any,
    cell::UnsafeCell,
    marker::PhantomData,
    mem::DropGuard,
    ptr::{NonNull, null_mut},
    sync::atomic::{AtomicUsize, Ordering},
};

use super::local::{self, TurnParticipation};

pub(super) mod node;
mod queue;
pub(super) use queue::Queue;

/// FIFO protection for ordinary shared state.
///
/// The lock must have one canonical address for as long as any reference
/// exists. Placing it behind another virtual alias requires external exclusion
/// of all simultaneous access through that alias.
pub struct TurnLock<T> {
    pub(super) queue: Queue,
    pub(super) value: UnsafeCell<T>,
}

// The MCS handoff transfers exclusive access to T to the next owner.
unsafe impl<T: Send> Sync for TurnLock<T> {}

impl<T> TurnLock<T> {
    pub const fn new(value: T) -> Self {
        Self {
            queue: Queue::new(),
            value: UnsafeCell::new(value),
        }
    }
}

/// The address of a borrowed or retained queue. Only an active Turn can
/// dereference it: borrowed members have the original borrow, while pinned
/// members have an owning count in the caller's separate pin storage.
#[derive(Clone, Copy)]
pub(super) struct QueueAddress<'object> {
    pub(super) pointer: NonNull<Queue>,
    pub(super) lifetime: PhantomData<&'object Queue>,
}

impl<'object> QueueAddress<'object> {
    pub(super) fn borrowed(queue: &'object Queue) -> Self {
        Self {
            pointer: NonNull::from(queue),
            lifetime: PhantomData,
        }
    }
}

// The address alone grants no access. Active plans retain the original
// borrow or pin and Queue provides its own synchronization.
unsafe impl Send for QueueAddress<'_> {}
unsafe impl Sync for QueueAddress<'_> {}

/// An existing stable count transferred into a plan, with its exact shared
/// view and selected physical Turn. No new count is taken during insertion.
pub struct TurnPin<'object> {
    pub(super) queue: QueueAddress<'object>,
    pub(super) view: NonNull<dyn Any + Sync>,
    count: NonNull<AtomicUsize>,
    contribution: usize,
    // Only a checked storage lookup supplies this provenance. A projected
    // ordinary reference can select a view but cannot recreate its owner.
    pub(super) source: Option<(NonNull<()>, NonNull<()>)>,
}

impl<'object> TurnPin<'object> {
    /// # Safety
    /// The caller transfers one live stable reference count. Its original
    /// allocation keeps the selected shared view and lock valid, at fixed
    /// addresses, until this contribution is returned. The complete value
    /// must be Send + Sync. No destructor or other owner can consume this
    /// contribution after the transfer. The supplied decrement is the exact
    /// encoding of that contribution in the original atomic. If supplied,
    /// source is the original storage owner and complete allocation, not the
    /// projected view; both must remain valid for the pin's lifetime.
    pub(in crate::metal) unsafe fn from_counted<T>(
        view: NonNull<dyn Any + Sync>,
        lock: &TurnLock<T>,
        count: NonNull<AtomicUsize>,
        contribution: usize,
        source: Option<(NonNull<()>, NonNull<()>)>,
    ) -> Self {
        Self {
            queue: QueueAddress {
                pointer: NonNull::from(&lock.queue),
                lifetime: PhantomData,
            },
            view,
            count,
            contribution,
            source,
        }
    }
}

impl Drop for TurnPin<'_> {
    fn drop(&mut self) {
        // All access to the selected view and queue is over before return.
        // The typed owner may reclaim immediately after this Release.
        unsafe { self.count.as_ref() }.fetch_sub(self.contribution, Ordering::Release);
    }
}

/// Caller-owned storage for the unique physical locks of one acquisition.
/// An ordinary workspace still pays only one pointer per lock.
pub struct TurnWorkspace<'object, const N: usize, const ROWS: usize = 1> {
    pub(super) queues: [[Option<QueueAddress<'object>>; N]; ROWS],
}

/// The actual locks remain borrowed or pinned until the attempt settles.
/// Only operations with dynamic members supply additional pin storage.
pub struct TurnPlan<'object, 'work> {
    pub(super) queues: &'work mut [Option<QueueAddress<'object>>],
    pub(super) pins: &'work mut [Option<TurnPin<'object>>],
    pub(super) length: usize,
    pub(super) overflowed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnPlanError {
    Capacity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnMode {
    /// Queue for the first member and attempt each remaining member once.
    Fast,
    /// Queue for each member in ascending canonical address order.
    Slow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TurnAcquireError {
    Empty,
    Capacity,
    Context,
    Busy,
}

impl Drop for TurnPlan<'_, '_> {
    fn drop(&mut self) {
        // Acquisition has already returned all queue nodes. Clear their
        // addresses before giving up any owning stable reference.
        self.queues[..self.length].fill(None);
        self.pins.fill_with(|| None);
    }
}

pub(super) fn acquire<R>(
    queues: &[Option<QueueAddress<'_>>],
    mode: TurnMode,
    queue_first: bool,
    operation: impl FnOnce() -> R,
) -> Result<R, TurnAcquireError> {
    let local = local::begin_turn(queues.len()).map_err(|error| match error {
        local::Error::Capacity => TurnAcquireError::Capacity,
        local::Error::Context => TurnAcquireError::Context,
    })?;
    let mut held = DropGuard::new(
        Held {
            queues,
            local,
            acquired: 0,
        },
        Held::release,
    );

    // Every node is initialized before the first publication.
    for index in 0..queues.len() {
        let node = held.local.node(index);
        node.next.store(null_mut(), Ordering::Relaxed);
        node.waiting.store(true, Ordering::Relaxed);
    }
    for (index, queue) in queues.iter().enumerate() {
        let queue = member(queue);
        let node = held.local.node(index);
        if mode == TurnMode::Slow || (index == 0 && queue_first) {
            queue.acquire(node);
        } else if !queue.attempt(node) {
            return Err(TurnAcquireError::Busy);
        }
        held.acquired += 1;
    }
    held.local.held();
    let result = operation();
    drop(held);
    Ok(result)
}

fn member<'a>(queue: &'a Option<QueueAddress<'_>>) -> &'a Queue {
    // The active acquisition borrows its plan, which holds every counted
    // pin until after all queue handoffs. Ordinary addresses borrow locks.
    unsafe {
        queue
            .as_ref()
            .expect("initialized plan member")
            .pointer
            .as_ref()
    }
}

/// Access to the complete set. Reborrowing this value serializes access even
/// when different roles name the same lock.
pub struct TurnAccess<'held> {
    pub(super) queues: &'held [Option<QueueAddress<'held>>],
    pub(super) pins: &'held [Option<TurnPin<'held>>],
    pub(super) local: PhantomData<*mut ()>,
}

struct Held<'object> {
    queues: &'object [Option<QueueAddress<'object>>],
    local: TurnParticipation,
    acquired: usize,
}

impl Held<'_> {
    fn release(self) {
        self.local.releasing();
        for index in (0..self.acquired).rev() {
            member(&self.queues[index]).release(self.local.node(index));
        }
        // The local token restores the outer state only after all handoffs.
    }
}
