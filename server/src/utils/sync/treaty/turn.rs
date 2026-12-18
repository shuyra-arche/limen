use core::{any::Any, marker::PhantomData, ptr};

use crate::utils::sync::turn::{
    QueueAddress, TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPin, TurnPlan,
    TurnPlanError, TurnWorkspace, acquire,
};

/// The lifetime of a single acquired set, invariant across short reborrows.
/// It grants no access and cannot substitute for checking the original
/// participants or for keeping them unchanged until commit.
#[derive(Clone, Copy)]
pub(crate) struct TurnScope<'held>(PhantomData<fn(&'held ()) -> &'held ()>);

impl<'held> TurnScope<'held> {
    pub(crate) fn new(_: &TurnAccess<'held>) -> Self {
        Self(PhantomData)
    }
}

impl<T> TurnLock<T> {
    /// Compare a resident position without borrowing the protected value.
    /// Owners using its address as a scope must keep the lock stationary
    /// from first publication. Equality says nothing about the live issue.
    pub(crate) fn holds_value_at(&self, address: usize) -> bool {
        core::mem::size_of::<T>() != 0 && self.value.get().addr() == address
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.value.get_mut()
    }

    /// Consume a privately owned lock. No borrowed plan can outlive it.
    pub(crate) fn into_inner(self) -> T {
        self.value.into_inner()
    }

    /// Queue for this lock and borrow its value for one ordinary operation.
    pub fn acquire<R>(
        &self,
        operation: impl for<'held> FnOnce(&'held mut T) -> R,
    ) -> Result<R, TurnAcquireError> {
        acquire(
            &[Some(QueueAddress::borrowed(&self.queue))],
            TurnMode::Fast,
            true,
            || {
                // The queue is exclusively held until the scoped callback ends.
                operation(unsafe { &mut *self.value.get() })
            },
        )
    }

    /// Borrow an uncontended lock without joining its queue. A failed attempt
    /// returns Busy and restores the original local synchronization state.
    pub(crate) fn attempt<R>(
        &self,
        operation: impl for<'held> FnOnce(&'held mut T) -> R,
    ) -> Result<R, TurnAcquireError> {
        acquire(
            &[Some(QueueAddress::borrowed(&self.queue))],
            TurnMode::Fast,
            false,
            || {
                // The same exclusive Turn protection applies on success.
                operation(unsafe { &mut *self.value.get() })
            },
        )
    }
}

impl<'object, const N: usize, const ROWS: usize> TurnWorkspace<'object, N, ROWS> {
    pub const fn new() -> Self {
        Self {
            queues: [[None; N]; ROWS],
        }
    }

    pub fn plan(&mut self) -> TurnPlan<'object, '_> {
        self.plan_with_pins(&mut [])
    }

    /// Explicit, caller-funded retention for dynamic lock members. A new
    /// plan starts empty even if an earlier plan was abandoned.
    pub fn plan_with_pins<'work>(
        &'work mut self,
        pins: &'work mut [Option<TurnPin<'object>>],
    ) -> TurnPlan<'object, 'work> {
        // Only the inserted prefix is reachable. A forgotten plan's raw
        // addresses cannot be read by a new plan with length zero.
        pins.fill_with(|| None);
        TurnPlan {
            queues: self.queues.as_flattened_mut(),
            pins,
            length: 0,
            overflowed: false,
        }
    }
}

impl<const N: usize, const ROWS: usize> Default for TurnWorkspace<'_, N, ROWS> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'object> TurnPlan<'object, '_> {
    /// A physical lock that is already present retains its original position.
    pub fn insert<T>(&mut self, lock: &'object TurnLock<T>) -> Result<(), TurnPlanError> {
        self.insert_address(QueueAddress::borrowed(&lock.queue))
    }

    /// Defer capacity rejection to acquisition when the whole set is required.
    /// Even after a duplicate, a truncated plan can never enter the closure.
    pub(crate) fn include<T>(&mut self, lock: &'object TurnLock<T>) {
        match self.insert(lock) {
            Ok(()) => {}
            Err(TurnPlanError::Capacity) => debug_assert!(self.overflowed),
        }
    }

    fn insert_address(&mut self, address: QueueAddress<'object>) -> Result<(), TurnPlanError> {
        if self.queues[..self.length]
            .iter()
            .flatten()
            .any(|queue| queue.pointer == address.pointer)
        {
            return Ok(());
        }
        let Some(slot) = self.queues.get_mut(self.length) else {
            self.overflowed = true;
            return Err(TurnPlanError::Capacity);
        };
        *slot = Some(address);
        self.length += 1;
        Ok(())
    }

    pub(crate) fn contains_pin<T>(&self, view: &(dyn Any + Sync), lock: &TurnLock<T>) -> bool {
        self.pins.iter().flatten().any(|original| {
            ptr::eq(original.queue.pointer.as_ptr(), &lock.queue)
                && ptr::eq(original.view.as_ptr(), view)
        })
    }

    /// Move an existing stable reference into the plan. Identical queue
    /// and view pairs need only one pin; different views of an already
    /// included queue still retain their own original count.
    pub fn insert_pinned(&mut self, pin: TurnPin<'object>) -> Result<(), TurnPlanError> {
        if self.pins.iter().flatten().any(|original| {
            original.queue.pointer == pin.queue.pointer
                && ptr::eq(original.view.as_ptr(), pin.view.as_ptr())
        }) {
            return Ok(());
        }
        let Some(index) = self.pins.iter().position(Option::is_none) else {
            self.overflowed = true;
            return Err(TurnPlanError::Capacity);
        };
        self.insert_address(pin.queue)?;
        self.pins[index] = Some(pin);
        Ok(())
    }

    /// Run `operation` only after acquiring the entire set. On Busy, all
    /// acquired locks and the original local interrupt state are settled.
    ///
    /// An operation must finish its shared-state changes before returning and
    /// move work that may wait or reacquire a Turn to the outside of the closure.
    pub fn acquire<R>(
        self,
        mode: TurnMode,
        operation: impl for<'held> FnOnce(&mut TurnAccess<'held>) -> R,
    ) -> Result<R, TurnAcquireError> {
        if self.overflowed {
            return Err(TurnAcquireError::Capacity);
        }
        if self.length == 0 {
            return Err(TurnAcquireError::Empty);
        }
        let queues = &mut self.queues[..self.length];
        if mode == TurnMode::Slow {
            queues.sort_unstable_by_key(|queue| {
                queue
                    .expect("initialized plan member")
                    .pointer
                    .as_ptr()
                    .addr()
            });
        }
        acquire(queues, mode, true, || {
            operation(&mut TurnAccess {
                queues,
                pins: &*self.pins,
                local: PhantomData,
            })
        })
    }
}

impl TurnAccess<'_> {
    /// Storage uses this only to recover a typed reference from a plan
    /// funded by that same original owner. Raw material never establishes
    /// a new lifetime without the owner's retained contribution.
    pub(crate) fn retained_source<R>(
        &self,
        owner: core::ptr::NonNull<()>,
        mut select: impl FnMut(core::ptr::NonNull<()>) -> Option<R>,
    ) -> Option<R> {
        self.pins.iter().flatten().find_map(|pin| {
            let (original, material) = pin.source?;
            if owner == original {
                select(material)
            } else {
                None
            }
        })
    }

    fn contains<T>(&self, lock: &TurnLock<T>) -> bool {
        self.queues
            .iter()
            .flatten()
            .any(|queue| ptr::eq(queue.pointer.as_ptr(), &lock.queue))
    }

    pub fn access<'borrow, T>(
        &'borrow mut self,
        lock: &'borrow TurnLock<T>,
    ) -> Option<&'borrow mut T> {
        if self.contains(lock) {
            // The private owner holds this exact queue, and the &mut borrow
            // prevents simultaneous accesses through the set.
            Some(unsafe { &mut *lock.value.get() })
        } else {
            None
        }
    }

    /// Find the original retained view, select its actual lock and an
    /// immutable field, and borrow both only for this joint commit. A view
    /// cannot select a different lock from the one it contributed.
    pub fn access_pinned<'borrow, T, U: ?Sized>(
        &'borrow mut self,
        select: impl for<'a> Fn(&'a dyn Any) -> Option<(&'a TurnLock<T>, &'a U)>,
    ) -> Option<(&'borrow mut T, &'borrow U)> {
        for pin in self.pins.iter().flatten() {
            // The plan owns this count for the whole acquired Turn.
            let view: &dyn Any = unsafe { pin.view.as_ref() };
            let Some((lock, value)) = select(view) else {
                continue;
            };
            if ptr::eq(pin.queue.pointer.as_ptr(), &lock.queue) && self.contains(lock) {
                // The exact queue is held, and the exclusive TurnAccess
                // borrow prevents another live borrow of its state.
                return Some((unsafe { &mut *lock.value.get() }, value));
            }
        }
        None
    }

    /// Borrow two distinct, already held locks together for one commit.
    /// Neither borrow can outlive this access to the complete set.
    pub fn access_pair<'borrow, T, U>(
        &'borrow mut self,
        first: &'borrow TurnLock<T>,
        second: &'borrow TurnLock<U>,
    ) -> Option<(&'borrow mut T, &'borrow mut U)> {
        if ptr::eq(&first.queue, &second.queue) || !self.contains(first) || !self.contains(second) {
            return None;
        }
        // Both queues are held by this set, and they guard distinct values.
        // The exclusive borrow of the set prevents any other live access.
        unsafe { Some((&mut *first.value.get(), &mut *second.value.get())) }
    }
}
