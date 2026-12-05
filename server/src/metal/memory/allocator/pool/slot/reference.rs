use core::{
    any::Any,
    marker::PhantomData,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::sync::treaty::{TurnAccess, TurnLock, TurnPin};

use super::super::{Error, GroupRecord, Pool, SourceError};
use super::{Claim, DestructionReceipt, Occupied, Publication, State};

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

/// A non-retaining lookup key with its original Pool scope, independent of
/// the value type. The lifetime keeps that Pool borrowed even after the
/// typed locator has been erased. No object address or reference is retained.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StableKey<'pool> {
    pool: usize,
    group: usize,
    slot: usize,
    publication: Publication,
    lifetime: PhantomData<&'pool ()>,
}

/// Non-retaining lookup identity in the actual Pool directory. The Pool
/// borrow keeps the directory alive, not the group mapping or object.
/// The publication number never repeats within this Pool, even after a
/// group and its slots are reused.
pub struct StableLocator<'pool, 'storage, T> {
    pool: &'pool Pool<'storage, Stable<T>>,
    group: usize,
    slot: usize,
    publication: Publication,
}

impl<T> Copy for StableLocator<'_, '_, T> {}

impl<T> Clone for StableLocator<'_, '_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> PartialEq for StableLocator<'_, '_, T> {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self.pool, other.pool)
            && self.group == other.group
            && self.slot == other.slot
            && self.publication == other.publication
    }
}

impl<T> Eq for StableLocator<'_, '_, T> {}

impl<'pool, T> StableLocator<'pool, '_, T> {
    /// Erase only the value type, not the original lookup scope or identity.
    pub fn key(self) -> StableKey<'pool> {
        StableKey {
            pool: core::ptr::from_ref(self.pool).addr(),
            group: self.group,
            slot: self.slot,
            publication: self.publication,
            lifetime: PhantomData,
        }
    }
}

impl<'pool, T: Sync> StableLocator<'pool, '_, T> {
    /// Resolve through the real directory before accessing any object bytes.
    /// A successful lookup contributes exactly one stable reference. The
    /// caller must still check the actual domain's admission.
    pub fn resolve(self) -> Result<Reference<'pool, T>, Error> {
        self.pool.resolve_key(self.key())
    }
}

impl<'storage, T: Sync> Pool<'storage, Stable<T>> {
    /// Resolve a type-erased key using its actual original typed Pool.
    /// A different Pool cannot qualify the key, even with the same local
    /// group, slot and publication. No object bytes are accessed until the
    /// original directory and publication have both been checked.
    pub fn resolve_key<'pool>(
        &'pool self,
        key: StableKey<'pool>,
    ) -> Result<Reference<'pool, T>, Error> {
        if key.pool != core::ptr::from_ref(self).addr() {
            return Err(Error::Stale);
        }
        self.state.acquire(|directory| {
            let entry = directory.groups.get(key.group).ok_or(Error::Stale)?;
            let Some(GroupRecord::Open(group)) = &entry.record else {
                return Err(Error::Stale);
            };
            if key.slot >= group.geometry.slots {
                return Err(Error::Stale);
            }
            // The Pool Turn keeps the current group mapped. Check its slot
            // word before accessing a possibly uninitialized or reused value.
            let slot = unsafe { group.slot(key.slot).as_ref() };
            if slot.state.get() != State::Published(key.publication) {
                return Err(Error::Stale);
            }
            // Publication requires the stable base owner. Its detach may
            // withdraw lookup concurrently, but reclamation must take this
            // same Pool Turn. A lookup that observed publication first can
            // therefore retain before the unique base is reclaimed.
            let stable = unsafe { NonNull::new_unchecked(slot.value.get().cast::<Stable<T>>()) };
            Reference::retain(stable)
        })?
    }

    /// Preflight all new stable objects from this Pool in the same joint
    /// Turn. Account for both actual free slots and non-reusing publications.
    /// The caller must retain the Turn and count the whole operation.
    pub fn check_publications_held(
        &self,
        held: &mut TurnAccess<'_>,
        count: usize,
    ) -> Result<(), Error> {
        let directory = held.access(&self.state).ok_or(SourceError::Protection)?;
        directory.check_slots(count)?;
        directory.next_publication.check(count)
    }

    /// Allocate one stable object, install the base owner in its actual
    /// receiver, and publish the locator and first counted reference together.
    /// All ordinary failures precede allocation. The caller must install the
    /// returned reference in the same joint commit if it backs a durable
    /// relationship, and must preflight every other participant first.
    pub fn occupy_stable_held<'pool, R>(
        &'pool self,
        held: &mut TurnAccess<'_>,
        receiver: &TurnLock<R>,
        select: impl FnOnce(&mut R) -> &mut Option<StableOwner<'pool, 'storage, T>>,
        value: T,
    ) -> Result<(StableLocator<'pool, 'storage, T>, Reference<'pool, T>), (T, Error)> {
        let Some((directory, receiver)) = held.access_pair(&self.state, receiver) else {
            return Err((value, SourceError::Protection.into()));
        };
        let position = select(receiver);
        if position.is_some() {
            return Err((value, Error::Receiver));
        }
        if let Err(error) = directory
            .check_slots(1)
            .and_then(|()| directory.next_publication.check(1))
        {
            return Err((value, error));
        }
        let mut reservation = None;
        if let Err(error) = self.reserve_to(directory, &mut reservation) {
            return Err((value, error));
        }
        // Nothing can consume the checked publication while this Turn holds.
        let publication = directory
            .next_publication
            .take()
            .expect("checked publication");
        // The base and the first reference are established together before
        // lookup can begin. No fallible retain is needed after allocation.
        let owner = reservation
            .expect("original reservation")
            .initialize(Stable {
                references: AtomicUsize::new(2),
                value,
            })
            .occupy()
            .stabilize();
        let stable = unsafe { NonNull::new_unchecked(owner.0.value()) };
        let reference = Reference {
            stable,
            lifetime: PhantomData,
        };
        let locator = StableLocator {
            pool: self,
            group: owner.0.position.group.0,
            slot: owner.0.position.index,
            publication,
        };
        owner.0.state().set(State::Published(publication));
        *position = Some(owner);
        Ok((locator, reference))
    }

    /// Publish lookup from the original durable stable owner under the Pool
    /// and owner Turns. A repeated publication returns the same identity.
    /// No new reference or allocation is created by publishing a locator.
    pub fn publish_lookup_held<'pool, R>(
        &'pool self,
        held: &mut TurnAccess<'_>,
        owner: &TurnLock<R>,
        select: impl FnOnce(&R) -> Option<&StableOwner<'pool, 'storage, T>>,
    ) -> Result<StableLocator<'pool, 'storage, T>, Error> {
        let (directory, owner) = held
            .access_pair(&self.state, owner)
            .ok_or(SourceError::Protection)?;
        let owner = select(owner).ok_or(Error::Receiver)?;
        if !core::ptr::eq(self, owner.0.pool) {
            return Err(Error::Receiver);
        }
        let slot = owner.0.state();
        let publication = match slot.get() {
            State::Published(publication) => publication,
            State::Occupied => {
                let publication = directory.next_publication.take()?;
                slot.set(State::Published(publication));
                publication
            }
            _ => unreachable!("original stable owner"),
        };
        Ok(StableLocator {
            pool: self,
            group: owner.0.position.group.0,
            slot: owner.0.position.index,
            publication,
        })
    }
}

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

impl<'pool, U: Any + Sync> ProjectedReference<'pool, U> {
    /// Transfer the original count and an actual shared view into a Turn.
    /// The lock is selected from that view; no weak address is promoted
    /// and no additional count is needed at the reference limit.
    pub fn into_turn<T>(
        self,
        select: impl for<'a> FnOnce(&'a U) -> &'a TurnLock<T>,
    ) -> TurnPin<'pool> {
        let view = self.get();
        let lock = select(view);
        let erased: &(dyn Any + Sync) = view;
        // The projection was constructed from a complete Send + Sync
        // allocation. Transfer its one count; the pin returns it after
        // the planned queue has settled.
        let pin = unsafe { TurnPin::from_counted(NonNull::from(erased), lock, self.count) };
        core::mem::forget(self);
        pin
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
        // This unique owner closes lookup at the slot's Release store. A
        // resolver already observing publication under the Pool Turn can
        // finish retaining; claim takes that Turn before checking the count.
        self.0.state().withdraw_lookup();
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
