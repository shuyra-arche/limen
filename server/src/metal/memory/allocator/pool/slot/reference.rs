use core::{
    marker::PhantomData,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::sync::treaty::{TurnAccess, TurnLock};

use super::super::{Error, SourceError};
use super::{Claim, DestructionReceipt, Occupied, State};

/// Fixed admission cap on simultaneous owners of a stable object, including
/// its base owner. It is independent of the Pool's supplied directory and slots.
pub const REFERENCE_LIMIT: usize = 64;

/// Opt-in stable storage. Only pools for stable values pay for the count.
pub struct Stable<T> {
    references: AtomicUsize,
    value: T,
}

impl<T> Stable<T> {
    pub const fn new(value: T) -> Self {
        Self {
            references: AtomicUsize::new(1),
            value,
        }
    }
}

/// The original base ownership after enabling references.
#[must_use]
pub struct StableOwner<'pool, 'storage, T>(Claim<'pool, 'storage, Stable<T>>);

/// Base ownership after the original owner has ended public lookup.
#[must_use]
pub struct Detached<'pool, 'storage, T>(Claim<'pool, 'storage, Stable<T>>);

/// The only right to destroy this detached value.
#[must_use]
pub struct Reclamation<'pool, 'storage, T>(Claim<'pool, 'storage, Stable<T>>);

/// One counted borrow of an object that cannot move or be reused.
#[must_use]
pub struct Reference<'pool, T> {
    stable: NonNull<Stable<T>>,
    lifetime: PhantomData<&'pool Stable<T>>,
}

// References only expose &T. Binding them to the Pool borrow keeps the
// mapping alive. The atomic count prohibits reuse until all have left.
unsafe impl<T: Send + Sync> Send for Reference<'_, T> {}
unsafe impl<T: Send + Sync> Sync for Reference<'_, T> {}

/// A shared view of one stable value. Both the count and the view originate
/// from a live Reference. The original complete type remains with its owner.
#[must_use]
pub struct ProjectedReference<'pool, U: ?Sized> {
    count: NonNull<AtomicUsize>,
    view: NonNull<U>,
    lifetime: PhantomData<&'pool U>,
}

// The sole public constructor checks the complete allocation is Send + Sync
// before erasure. This handle exposes only shared access to its projected U.
unsafe impl<U: ?Sized + Sync> Send for ProjectedReference<'_, U> {}
unsafe impl<U: ?Sized + Sync> Sync for ProjectedReference<'_, U> {}

impl<U: ?Sized> ProjectedReference<'_, U> {
    pub fn get(&self) -> &U {
        // This count keeps the original value and the shared view live.
        unsafe { self.view.as_ref() }
    }

    pub fn try_retain(&self) -> Result<Self, Error> {
        retain_count(unsafe { self.count.as_ref() })?;
        Ok(Self {
            count: self.count,
            view: self.view,
            lifetime: PhantomData,
        })
    }
}

impl<U: ?Sized> Drop for ProjectedReference<'_, U> {
    fn drop(&mut self) {
        // The typed owner may reclaim immediately after the final decrement.
        unsafe { self.count.as_ref() }.fetch_sub(1, Ordering::Release);
    }
}

impl<'pool, 'storage, T> Occupied<'pool, 'storage, Stable<T>> {
    /// Enable counted references and keep the unique base ownership.
    pub fn stabilize(self) -> StableOwner<'pool, 'storage, T> {
        StableOwner(self.0)
    }
}

impl<'pool, 'storage, T> StableOwner<'pool, 'storage, T> {
    /// Call through the original published owner under its lookup protection.
    pub fn reference(&self) -> Result<Reference<'pool, T>, Error>
    where
        T: Sync,
    {
        // The unique base owner still keeps the initialized value live.
        let stable = unsafe { NonNull::new_unchecked(self.0.value()) };
        Reference::retain(stable)
    }

    /// The domain moves the base ownership out of its lookup position before
    /// handing it to retirement. Previously issued references remain valid.
    pub fn detach(self) -> Detached<'pool, 'storage, T> {
        Detached(self.0)
    }
}

impl<'pool, T> Reference<'pool, T> {
    pub fn get(&self) -> &T {
        // This reference holds a counted live interest, including through
        // detachment and independently of the scope of the lookup lock.
        unsafe { &self.stable.as_ref().value }
    }

    pub fn try_retain(&self) -> Result<Self, Error> {
        Self::retain(self.stable)
    }

    /// Transfer this existing count into a shareable projection. A projection
    /// may erase the concrete type, so this boundary checks the whole T.
    pub fn project<U: ?Sized + Sync>(
        self,
        project: impl for<'a> FnOnce(&'a T) -> &'a U,
    ) -> ProjectedReference<'pool, U>
    where
        T: Send + Sync,
    {
        // The counted slot cannot move. Construct the view before moving its
        // count so unwinding the callback releases the original Reference.
        let stable = unsafe { self.stable.as_ref() };
        let view = project(&stable.value);
        let projected = ProjectedReference {
            count: NonNull::from(&stable.references),
            view: NonNull::from(view),
            lifetime: PhantomData,
        };
        core::mem::forget(self);
        projected
    }

    fn retain(stable: NonNull<Stable<T>>) -> Result<Self, Error> {
        // The caller still holds the base owner or a counted reference.
        let references = unsafe { &stable.as_ref().references };
        retain_count(references)?;
        Ok(Self {
            stable,
            lifetime: PhantomData,
        })
    }
}

fn retain_count(references: &AtomicUsize) -> Result<(), Error> {
    let current = references.load(Ordering::Relaxed);
    if current == 0 {
        return Err(Error::Stale);
    }
    if current >= REFERENCE_LIMIT {
        return Err(Error::References);
    }
    // Make one attempt. Contention or spurious failure is retryable by the caller.
    references
        .compare_exchange_weak(current, current + 1, Ordering::Relaxed, Ordering::Relaxed)
        .map_err(|_| Error::Busy)?;
    Ok(())
}

impl<T> Drop for Reference<'_, T> {
    fn drop(&mut self) {
        // All accesses through this reference end before the Release. After
        // the decrement the reclaimer may immediately destroy the object.
        unsafe {
            self.stable
                .as_ref()
                .references
                .fetch_sub(1, Ordering::Release)
        };
    }
}

impl<'pool, 'storage, T> Detached<'pool, 'storage, T> {
    /// Claim into the original exclusive recovery position.
    pub fn claim(
        self,
        receiver: &mut Option<Reclamation<'pool, 'storage, T>>,
    ) -> Result<(), (Self, Error)> {
        let mut detached = Some(self);
        let pool = detached.as_ref().expect("original detach").0.pool;
        match pool
            .state
            .acquire(|_| detached.take().expect("single claim").claim_to(receiver))
        {
            Ok(result) => result,
            Err(error) => Err((detached.expect("no claim accepted"), error.into())),
        }
    }

    /// Claim and transfer the destruction right in the existing joint plan.
    pub fn claim_held<R>(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &TurnLock<R>,
        select: impl FnOnce(&mut R) -> &mut Option<Reclamation<'pool, 'storage, T>>,
    ) -> Result<(), (Self, Error)> {
        let Some((_state, receiver)) = held.access_pair(&self.0.pool.state, receiver) else {
            return Err((self, SourceError::Protection.into()));
        };
        self.claim_to(select(receiver))
    }

    fn claim_to(
        self,
        receiver: &mut Option<Reclamation<'pool, 'storage, T>>,
    ) -> Result<(), (Self, Error)> {
        if receiver.is_some() {
            return Err((self, Error::Receiver));
        }
        let stable = unsafe { &*self.0.value() };
        // The original lookup owner has been consumed. Existing references
        // can retain only while they keep a count above one. Acquire of the
        // final Release decrement orders all their access before destruction.
        if stable.references.load(Ordering::Acquire) != 1 {
            return Err((self, Error::References));
        }
        stable.references.store(0, Ordering::Relaxed);
        let slot = self.0.state();
        assert_eq!(slot.get(), State::Occupied);
        slot.set(State::Reclaiming);
        *receiver = Some(Reclamation(self.0));
        Ok(())
    }
}

impl<'pool, 'storage, T> Reclamation<'pool, 'storage, T> {
    /// Finish the unique destructor outside the Turn and publish completion
    /// in the original slot before returning. An interrupted or panicking
    /// destructor retains the slot; it cannot be run again from the Pool.
    pub fn destroy(self) -> Result<DestructionReceipt<'pool, 'storage, Stable<T>>, (Self, Error)> {
        self.0
            .destroy(State::Reclaiming)
            .map_err(|(claim, error)| (Self(claim), error))
    }
}
