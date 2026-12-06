use core::{
    any::Any,
    marker::PhantomData,
    num::NonZeroUsize,
    ptr::NonNull,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnPin, TurnPlan};

use super::super::{Directory, Error, GroupRecord, Pool, SourceError};
use super::{Claim, DestructionReceipt, Occupied, Publication, Slot, SlotPosition, State};

/// Fixed admission cap on simultaneous owners of a stable object, including
/// its base owner. It is independent of the Pool's supplied directory and slots.
pub const REFERENCE_LIMIT: usize = 64;

// A plan-funded object reserves one of the existing contributions for a
// transient joint plan. The active bit is that contribution, not an
// additional count. All ordinary and plan admissions use the same atomic.
const PLAN_RESERVED: usize = 1 << (usize::BITS - 1);
const PLAN_ACTIVE: usize = PLAN_RESERVED >> 1;
// A pool-owned base lives in the original slot rather than a separately
// supplied linear token. Closing its lookup keeps the exact publication
// number available to its typed retirement authority.
const POOL_OWNED: usize = PLAN_ACTIVE >> 1;
const LOOKUP_CLOSED: usize = POOL_OWNED >> 1;
const COUNT_MASK: usize = !(PLAN_RESERVED | PLAN_ACTIVE | POOL_OWNED | LOOKUP_CLOSED);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StablePhase {
    Published,
    Detached,
}

/// Position of a bounded discovery pass over actual mapped groups. It
/// does not retain a group, publication, or obligation.
#[derive(Default)]
pub(crate) struct ManagedCursor {
    group: usize,
    slot: usize,
}

pub(crate) enum ManagedDiscovery<'pool> {
    Found(StableKey<'pool>),
    More,
    End,
}

const MANAGED_SCAN_LIMIT: usize = 64;

fn managed_phase(account: usize) -> Option<StablePhase> {
    if account & POOL_OWNED == 0 {
        None
    } else if account & LOOKUP_CLOSED == 0 {
        Some(StablePhase::Published)
    } else {
        Some(StablePhase::Detached)
    }
}

/// Opt-in stable storage. Only pools for stable values pay for the count.
#[derive(Debug)]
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

    /// Reserve one of the same 64 contributions for a short-lived Turn.
    /// Ordinary admission then allows the base and at most 62 other
    /// references. A competing plan returns Busy rather than consuming
    /// ordinary capacity or waiting with a partly acquired plan.
    pub const fn with_turn(value: T) -> Self {
        Self {
            references: AtomicUsize::new(PLAN_RESERVED | 1),
            value,
        }
    }

    /// Recover an exclusive unpublished input after a refused admission.
    pub fn into_inner(self) -> T {
        self.value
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

/// One published position in an actual Pool. Directory and group admission
/// bound both coordinates; neither takes bits from the publication sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PublishedSlot {
    group: u32,
    slot: u32,
    publication: Publication,
}

impl PublishedSlot {
    fn new(group: usize, slot: usize, publication: Publication) -> Self {
        Self {
            group: u32::try_from(group).expect("admitted directory index"),
            slot: u32::try_from(slot).expect("admitted group index"),
            publication,
        }
    }
}

/// A non-retaining lookup key with its original Pool scope, independent of
/// the value type. The lifetime keeps that Pool borrowed even after the
/// typed locator has been erased. No object address or reference is retained.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StableKey<'pool> {
    pool: NonZeroUsize,
    position: PublishedSlot,
    lifetime: PhantomData<&'pool ()>,
}

impl StableKey<'_> {
    pub(crate) fn scope(self) -> usize {
        self.pool.get()
    }

    /// Coordinates interpreted only by the original typed Pool.
    pub(crate) fn coordinates(self) -> (u32, u32) {
        (self.position.group, self.position.slot)
    }

    /// The non-reusing publication number within this exact Pool.
    pub(crate) fn publication(self) -> core::num::NonZeroU64 {
        core::num::NonZeroU64::new(self.position.publication.0 as u64)
            .expect("issued publication is nonzero")
    }
}

/// Non-retaining lookup identity in the actual Pool directory. The Pool
/// borrow keeps the directory alive, not the group mapping or object.
/// The publication number never repeats within this Pool, even after a
/// group and its slots are reused.
pub struct StableLocator<'pool, 'storage, T> {
    pool: &'pool Pool<'storage, Stable<T>>,
    position: PublishedSlot,
}

impl<T> Copy for StableLocator<'_, '_, T> {}

impl<T> Clone for StableLocator<'_, '_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> PartialEq for StableLocator<'_, '_, T> {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self.pool, other.pool) && self.position == other.position
    }
}

impl<T> Eq for StableLocator<'_, '_, T> {}

impl<'pool, T> StableLocator<'pool, '_, T> {
    /// Erase only the value type, not the original lookup scope or identity.
    pub fn key(self) -> StableKey<'pool> {
        StableKey {
            pool: NonZeroUsize::new(core::ptr::from_ref(self.pool).addr()).expect("borrowed Pool"),
            position: self.position,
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
        self.with_published(key, true, Reference::retain)
    }

    // The original directory must remain protected while these raw positions
    // are used. Both ordinary and reserved lookup qualify the publication
    // before accessing any initialized value bytes.
    fn published_slot(
        &self,
        directory: &Directory<'storage, Stable<T>>,
        key: StableKey<'_>,
    ) -> Result<NonNull<Slot<Stable<T>>>, Error> {
        if key.pool.get() != core::ptr::from_ref(self).addr() {
            return Err(Error::Stale);
        }
        let position = key.position;
        let entry = directory
            .groups
            .get(position.group as usize)
            .ok_or(Error::Stale)?;
        let Some(GroupRecord::Open(group)) = &entry.record else {
            return Err(Error::Stale);
        };
        if position.slot as usize >= group.geometry.slots {
            return Err(Error::Stale);
        }
        let slot = group.slot(position.slot as usize);
        // The protected open group keeps this slot mapped.
        if unsafe { slot.as_ref().state.get() } != State::Published(position.publication) {
            return Err(Error::Stale);
        }
        Ok(slot)
    }

    fn with_published<R>(
        &self,
        key: StableKey<'_>,
        wait: bool,
        resolve: impl FnOnce(NonNull<Stable<T>>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        if key.pool.get() != core::ptr::from_ref(self).addr() {
            return Err(Error::Stale);
        }
        let lookup = |directory: &mut Directory<'storage, Stable<T>>| {
            let slot = self.published_slot(directory, key)?;
            // The exact published value remains initialized until the same
            // directory Turn admits destruction or reuse.
            let stable =
                unsafe { NonNull::new_unchecked(slot.as_ref().value.get().cast::<Stable<T>>()) };
            if unsafe { stable.as_ref().references.load(Ordering::Acquire) } & LOOKUP_CLOSED != 0 {
                return Err(Error::Stale);
            }
            resolve(stable)
        };
        if wait {
            self.state.acquire(lookup)?
        } else {
            self.state.attempt(lookup).map_err(|error| match error {
                TurnAcquireError::Busy => Error::Busy,
                other => other.into(),
            })?
        }
    }

    /// Join the exact published object's actual Turn through its reserved
    /// contribution. Directory contention and a competing plan return Busy;
    /// ordinary reference saturation cannot refuse this admission. The caller
    /// must abandon the partial plan on any failure. Repeated selection of
    /// the same lock and view in one plan consumes no additional count.
    pub fn plan_key<'pool, U: Any + Sync, S>(
        &'pool self,
        key: StableKey<'pool>,
        plan: &mut TurnPlan<'pool, '_>,
        select: impl for<'a> FnOnce(&'a T) -> (&'a U, &'a TurnLock<S>),
    ) -> Result<(), Error>
    where
        T: Send,
    {
        self.with_published(key, false, |original| {
            // The directory keeps the checked publication mapped until the
            // new contribution has been established.
            unsafe { self.plan_original(original, plan, select) }
        })
    }

    /// Join a published position through the caller's actual typed Pool.
    /// The coordinates and publication came from that Pool's issued key;
    /// they never grant access until directory lookup checks both.
    pub(crate) fn plan_position<'pool, U: Any + Sync, S>(
        &'pool self,
        coordinates: (u32, u32),
        publication: core::num::NonZeroU64,
        plan: &mut TurnPlan<'pool, '_>,
        select: impl for<'a> FnOnce(&'a T) -> (&'a U, &'a TurnLock<S>),
    ) -> Result<(), Error>
    where
        T: Send,
    {
        let key = self.position_key(coordinates, publication)?;
        self.plan_key(key, plan, select)
    }

    pub(crate) fn position_key(
        &self,
        coordinates: (u32, u32),
        publication: core::num::NonZeroU64,
    ) -> Result<StableKey<'_>, Error> {
        let publication = usize::try_from(publication.get()).map_err(|_| Error::Stale)?;
        Ok(StableKey {
            pool: NonZeroUsize::new(core::ptr::from_ref(self).addr()).expect("borrowed Pool"),
            position: PublishedSlot {
                group: coordinates.0,
                slot: coordinates.1,
                publication: Publication(publication),
            },
            lifetime: PhantomData,
        })
    }

    // SAFETY: the caller keeps the complete original allocation of this
    // Pool alive until this function has established its own contribution.
    unsafe fn plan_original<'pool, U: Any + Sync, S>(
        &'pool self,
        original: NonNull<Stable<T>>,
        plan: &mut TurnPlan<'pool, '_>,
        select: impl for<'a> FnOnce(&'a T) -> (&'a U, &'a TurnLock<S>),
    ) -> Result<(), Error>
    where
        T: Send,
    {
        let stable = unsafe { original.as_ref() };
        let (view, lock) = select(&stable.value);
        let erased: &(dyn Any + Sync) = view;
        if plan.contains_pin(erased, lock) {
            return Ok(());
        }
        retain_plan(&stable.references)?;
        let pin = unsafe {
            TurnPin::from_counted(
                NonNull::from(erased),
                lock,
                NonNull::from(&stable.references),
                PLAN_ACTIVE,
                Some((NonNull::from(self).cast(), original.cast())),
            )
        };
        plan.insert_pinned(pin)
            .map_err(|_| SourceError::Capacity.into())
    }

    /// Add an ordinary reference to an exact value already pinned in this
    /// complete Turn. The original Pool and pin qualify the full typed
    /// allocation; the predicate selects its domain identity without lookup
    /// or reacquiring the Pool. Returning the pin cannot invalidate the
    /// newly counted reference.
    pub fn retain_planned<'pool>(
        &'pool self,
        held: &TurnAccess<'_>,
        identify: impl Fn(&T) -> bool,
    ) -> Result<Reference<'pool, T>, Error>
    where
        T: Send,
    {
        held.retained_source(NonNull::from(self).cast(), |material| {
            let original = material.cast::<Stable<T>>();
            // Only this Pool could have established this complete allocation
            // provenance, and the plan still owns its original contribution.
            if identify(unsafe { &original.as_ref().value }) {
                Some(Reference::retain(original))
            } else {
                None
            }
        })
        .ok_or(Error::Stale)?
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
    /// All ordinary failures precede initialization and return the original
    /// input. The constructor receives the exact new key, after consuming its
    /// publication number but before reserving the slot. It must perform only
    /// local, infallible construction, without acquiring Turns or publishing
    /// the key. The caller must preflight every other participant and install
    /// the returned reference in the same commit for a durable relationship.
    pub fn occupy_stable_held<'pool, R, I>(
        &'pool self,
        held: &mut TurnAccess<'_>,
        receiver: &TurnLock<R>,
        select: impl FnOnce(&mut R) -> &mut Option<StableOwner<'pool, 'storage, T>>,
        input: I,
        initialize: impl FnOnce(I, StableKey<'pool>) -> Stable<T>,
    ) -> Result<(StableLocator<'pool, 'storage, T>, Reference<'pool, T>), (I, Error)> {
        let Some((directory, receiver)) = held.access_pair(&self.state, receiver) else {
            return Err((input, SourceError::Protection.into()));
        };
        let position = select(receiver);
        if position.is_some() {
            return Err((input, Error::Receiver));
        }
        let (locator, owner, reference) = self.initialize_stable(directory, input, initialize)?;
        *position = Some(owner);
        Ok((locator, reference))
    }

    /// Publish a stable value whose base ownership belongs to the original
    /// typed Pool. The caller preflights and installs the first domain
    /// relationship in the same held Turn. No external base token is issued.
    pub(crate) fn occupy_managed_held<'pool, I>(
        &'pool self,
        held: &mut TurnAccess<'_>,
        input: I,
        initialize: impl FnOnce(I, StableKey<'pool>) -> T,
    ) -> Result<(StableLocator<'pool, 'storage, T>, Reference<'pool, T>), (I, Error)>
    where
        T: Send,
    {
        let Some(directory) = held.access(&self.state) else {
            return Err((input, SourceError::Protection.into()));
        };
        // Reserve the retirement plan contribution at construction. An
        // ordinary-reference limit cannot later prevent typed retirement.
        let (locator, owner, reference) =
            self.initialize_stable(directory, input, |input, key| {
                Stable::with_turn(initialize(input, key))
            })?;
        owner.transfer_to_pool();
        Ok((locator, reference))
    }

    fn initialize_stable<'pool, I>(
        &'pool self,
        directory: &mut Directory<'storage, Stable<T>>,
        input: I,
        initialize: impl FnOnce(I, StableKey<'pool>) -> Stable<T>,
    ) -> Result<
        (
            StableLocator<'pool, 'storage, T>,
            StableOwner<'pool, 'storage, T>,
            Reference<'pool, T>,
        ),
        (I, Error),
    > {
        if let Err(error) = directory
            .check_slots(1)
            .and_then(|()| directory.next_publication.check(1))
        {
            return Err((input, error));
        }
        // The protected free-chain head is the exact next slot. Consume the
        // publication before calling the constructor so even an abandoned
        // construction cannot expose a key that a later object will reuse.
        let group = directory
            .partial
            .or(directory.empty)
            .expect("checked free slot");
        let slot = directory.group(group).head.expect("checked free slot");
        let publication = directory
            .next_publication
            .take()
            .expect("checked publication");
        let locator = StableLocator {
            pool: self,
            position: PublishedSlot::new(group.0, slot, publication),
        };
        let mut value = initialize(input, locator.key());
        // Construction has no access to either held participant. The
        // preflighted free slot is still available and no failure remains.
        let mut reservation = None;
        self.reserve_to(directory, &mut reservation)
            .expect("checked free slot");
        // The base and the first reference are established together before
        // lookup can begin. No fallible retain is needed after allocation.
        *value.references.get_mut() += 1;
        let owner = reservation
            .expect("original reservation")
            .initialize(value)
            .occupy()
            .stabilize();
        let stable = unsafe { NonNull::new_unchecked(owner.0.value()) };
        let reference = Reference {
            stable,
            lifetime: PhantomData,
        };
        debug_assert_eq!(owner.0.position.group.0, locator.position.group as usize);
        debug_assert_eq!(owner.0.position.index, locator.position.slot as usize);
        owner.0.state().set(State::Published(publication));
        Ok((locator, owner, reference))
    }

    /// Read immutable domain identity in either pool-owned phase. This
    /// scoped observation supplies no reference or permission to mutate T.
    pub(crate) fn inspect_managed<R>(
        &self,
        key: StableKey<'_>,
        inspect: impl for<'a> FnOnce(&'a T, StablePhase) -> R,
    ) -> Result<R, Error> {
        if key.pool.get() != core::ptr::from_ref(self).addr() {
            return Err(Error::Stale);
        }
        self.state
            .attempt(|directory| {
                let slot = self.published_slot(directory, key)?;
                let stable = unsafe { &*slot.as_ref().value.get().cast::<Stable<T>>() };
                let phase = managed_phase(stable.references.load(Ordering::Acquire))
                    .ok_or(Error::Receiver)?;
                Ok(inspect(&stable.value, phase))
            })
            .map_err(|error| match error {
                TurnAcquireError::Busy => Error::Busy,
                other => other.into(),
            })?
    }

    /// Discover at most one matching pool-owned publication. Only the
    /// actual directory is traversed; neither free nor externally owned
    /// slots contribute candidates. The predicate may inspect immutable
    /// domain identity, not acquire other Turns. Each group advance and
    /// examined slot consumes one unit of the bounded budget.
    pub(crate) fn discover_managed<'pool>(
        &'pool self,
        cursor: &mut ManagedCursor,
        budget: usize,
        mut select: impl FnMut(&T, StablePhase) -> bool,
    ) -> Result<ManagedDiscovery<'pool>, Error> {
        self.state
            .attempt(|directory| {
                for _ in 0..budget.min(MANAGED_SCAN_LIMIT) {
                    if cursor.group >= directory.extent {
                        *cursor = ManagedCursor::default();
                        return ManagedDiscovery::End;
                    }
                    let group = cursor.group;
                    if let Some(GroupRecord::Open(record)) = &directory.groups[group].record
                        && cursor.slot < record.geometry.slots
                    {
                        let index = cursor.slot;
                        cursor.slot += 1;
                        // The original directory keeps the group mapped.
                        let slot = unsafe { record.slot(index).as_ref() };
                        if let State::Published(publication) = slot.state.get() {
                            // Reclaim and reuse both require this directory Turn.
                            let stable = unsafe { &*slot.value.get().cast::<Stable<T>>() };
                            if let Some(phase) =
                                managed_phase(stable.references.load(Ordering::Acquire))
                                && select(&stable.value, phase)
                            {
                                return ManagedDiscovery::Found(
                                    StableLocator {
                                        pool: self,
                                        position: PublishedSlot::new(group, index, publication),
                                    }
                                    .key(),
                                );
                            }
                        }
                    } else {
                        cursor.group += 1;
                        cursor.slot = 0;
                    }
                }
                ManagedDiscovery::More
            })
            .map_err(|error| match error {
                TurnAcquireError::Busy => Error::Busy,
                other => other.into(),
            })
    }

    /// After the domain has preflighted its exact retirement under this
    /// joint Turn, close lookup without losing the original typed ownership
    /// or publication identity. The original plan pin must still be held.
    ///
    /// An operation settling its last held relationship may present that
    /// exact counted reference. It must end the relationship in the same
    /// Turn after successful detachment. Physical return still requires
    /// both that reference and the plan pin to leave.
    pub(crate) fn detach_managed_held<U: ?Sized>(
        &self,
        held: &mut TurnAccess<'_>,
        key: StableKey<'_>,
        retiring: Option<&ProjectedReference<'_, U>>,
    ) -> Result<(), Error>
    where
        T: Send,
    {
        self.with_managed_account(held, key, |_, references| {
            Self::close_managed(references, retiring)
        })
    }

    /// Select the actual last reference from another protected owner in the
    /// same joint Turn. The reference cannot escape the selection borrow.
    pub(crate) fn detach_managed_position_held<'reference, U: ?Sized + 'reference>(
        &self,
        held: &mut TurnAccess<'_>,
        coordinates: (u32, u32),
        publication: core::num::NonZeroU64,
        select: impl for<'a> FnOnce(
            &'a mut TurnAccess<'_>,
        ) -> Option<&'a ProjectedReference<'reference, U>>,
    ) -> Result<(), Error>
    where
        T: Send,
    {
        let key = self.position_key(coordinates, publication)?;
        self.with_managed_account(held, key, |held, references| {
            let retiring = select(held).ok_or(Error::Receiver)?;
            Self::close_managed(references, Some(retiring))
        })
    }

    fn with_managed_account<R>(
        &self,
        held: &mut TurnAccess<'_>,
        key: StableKey<'_>,
        operation: impl FnOnce(&mut TurnAccess<'_>, &AtomicUsize) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let slot = {
            let directory = held.access(&self.state).ok_or(SourceError::Protection)?;
            self.published_slot(directory, key)?
        };
        let original =
            unsafe { NonNull::new_unchecked(slot.as_ref().value.get().cast::<Stable<T>>()) };
        // Only the exact plan contribution can admit the domain's closing
        // transaction; another plan's pin is not sufficient.
        held.retained_source(NonNull::from(self).cast(), |material| {
            (material == original.cast()).then_some(())
        })
        .ok_or(SourceError::Protection)?;
        let references = unsafe { &original.as_ref().references };
        // The directory and exact original pin remain protected throughout
        // the scoped operation, even while it borrows another held owner.
        operation(held, references)
    }

    fn close_managed<U: ?Sized>(
        references: &AtomicUsize,
        retiring: Option<&ProjectedReference<'_, U>>,
    ) -> Result<(), Error> {
        let account = references.load(Ordering::Acquire);
        if account & POOL_OWNED == 0 || account & LOOKUP_CLOSED != 0 {
            return Err(Error::Receiver);
        }
        if account & PLAN_ACTIVE == 0 {
            return Err(SourceError::Protection.into());
        }
        let count = if let Some(reference) = retiring {
            if reference.count != NonNull::from(references) {
                return Err(Error::Receiver);
            }
            2
        } else {
            1
        };
        if account & COUNT_MASK != count {
            return Err(Error::References);
        }
        // Retaining from an existing ordinary reference does not acquire
        // the directory Turn. Close lookup against the exact account so a
        // concurrent retain cannot slip between the check and detachment.
        references
            .compare_exchange(
                account,
                account | LOOKUP_CLOSED,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|_| Error::Busy)?;
        Ok(())
    }

    /// Move a settled detached value out once, after its plan pin has left.
    /// A refused return leaves the exact original publication discoverable.
    /// The returned value is destroyed outside the directory Turn.
    #[cfg(test)]
    pub(crate) fn take_managed_held(
        &self,
        held: &mut TurnAccess<'_>,
        key: StableKey<'_>,
    ) -> Result<T, Error> {
        let directory = held.access(&self.state).ok_or(SourceError::Protection)?;
        self.take_managed_from(directory, key)
    }

    /// The same exact typed return without an external receiving position.
    /// Directory contention leaves the detached publication recoverable.
    pub(crate) fn take_managed(&self, key: StableKey<'_>) -> Result<T, Error> {
        self.state
            .attempt(|directory| self.take_managed_from(directory, key))
            .map_err(|error| match error {
                TurnAcquireError::Busy => Error::Busy,
                other => other.into(),
            })?
    }

    fn take_managed_from(
        &self,
        directory: &mut Directory<'storage, Stable<T>>,
        key: StableKey<'_>,
    ) -> Result<T, Error> {
        let slot = self.published_slot(directory, key)?;
        let stable = unsafe { slot.as_ref().value.get().cast::<Stable<T>>() };
        let account = unsafe { (*stable).references.load(Ordering::Acquire) };
        if account & (POOL_OWNED | LOOKUP_CLOSED) != (POOL_OWNED | LOOKUP_CLOSED) {
            return Err(Error::Receiver);
        }
        if account & (COUNT_MASK | PLAN_ACTIVE) != 1 {
            return Err(Error::References);
        }
        let group = key.position.group as usize;
        let position = SlotPosition {
            group: directory.groups[group].id(group).ok_or(Error::Stale)?,
            index: key.position.slot as usize,
        };
        directory.release(position, State::Published(key.position.publication))?;
        // The directory Turn still excludes reuse and group retirement.
        Ok(unsafe { stable.read() }.into_inner())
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
            position: PublishedSlot::new(
                owner.0.position.group.0,
                owner.0.position.index,
                publication,
            ),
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
        let pin =
            unsafe { TurnPin::from_counted(NonNull::from(erased), lock, self.count, 1, None) };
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
    // Consume the unique external token while its original Pool Turn still
    // protects the newly published slot. The Pool now owns the base.
    fn transfer_to_pool(self) {
        let references = unsafe { &(*self.0.value()).references };
        let original = references.fetch_or(POOL_OWNED, Ordering::Relaxed);
        assert_eq!(original & (POOL_OWNED | LOOKUP_CLOSED), 0);
    }

    /// The unique base owner keeps the immutable view live for its borrow.
    pub fn get(&self) -> &T {
        unsafe { &(*self.0.value()).value }
    }

    /// Join this original published object's Turn from its base owner.
    /// The base borrow already keeps the value live, so this does not take
    /// a separate directory Turn before the joint acquisition.
    pub fn plan<U: Any + Sync, S>(
        &self,
        plan: &mut TurnPlan<'pool, '_>,
        select: impl for<'a> FnOnce(&'a T) -> (&'a U, &'a TurnLock<S>),
    ) -> Result<(), Error>
    where
        T: Send + Sync,
    {
        if !matches!(self.0.state().get(), State::Published(_)) {
            return Err(Error::Stale);
        }
        // This unique base owner is borrowed until the plan has its own
        // count. Its Pool and the complete typed allocation are unchanged.
        let original = unsafe { NonNull::new_unchecked(self.0.value()) };
        unsafe { self.0.pool.plan_original(original, plan, select) }
    }

    /// Caller holds the original Pool Turn, excluding new directory lookups.
    /// An existing reserved plan pin does not count as an ordinary reference.
    pub fn ordinary_references(&self) -> usize {
        unsafe { &(*self.0.value()).references }.load(Ordering::Acquire) & COUNT_MASK
    }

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
    let count = current & COUNT_MASK;
    if count == 0 || current & LOOKUP_CLOSED != 0 {
        return Err(Error::Stale);
    }
    let limit = REFERENCE_LIMIT - usize::from(current & PLAN_RESERVED != 0);
    if count >= limit {
        return Err(Error::References);
    }
    // Make one attempt. Contention or spurious failure is retryable by the caller.
    references
        .compare_exchange_weak(current, current + 1, Ordering::Relaxed, Ordering::Relaxed)
        .map_err(|_| Error::Busy)?;
    Ok(())
}

fn retain_plan(references: &AtomicUsize) -> Result<(), Error> {
    let current = references.load(Ordering::Relaxed);
    if current & COUNT_MASK == 0 || current & LOOKUP_CLOSED != 0 {
        return Err(Error::Stale);
    }
    if current & PLAN_RESERVED == 0 {
        return Err(Error::Receiver);
    }
    if current & PLAN_ACTIVE != 0 {
        return Err(Error::Busy);
    }
    references
        .compare_exchange(
            current,
            current | PLAN_ACTIVE,
            Ordering::Relaxed,
            Ordering::Relaxed,
        )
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
    /// The detached base still owns the original immutable value.
    pub fn get(&self) -> &T {
        unsafe { &(*self.0.value()).value }
    }

    /// Move the unique detached value out under the original Pool Turn.
    /// No reference or pin may remain. The caller owns the returned value
    /// and must end its domain obligations outside the acquired Turn.
    pub fn take_held(self, held: &mut TurnAccess<'_>) -> Result<T, (Self, Error)> {
        let Some(directory) = held.access(&self.0.pool.state) else {
            return Err((self, SourceError::Protection.into()));
        };
        let stable = unsafe { &*self.0.value() };
        if stable.references.load(Ordering::Acquire) & !PLAN_RESERVED != 1 {
            return Err((self, Error::References));
        }
        if let Err(error) = directory.release(self.0.position, State::Occupied) {
            return Err((self, error));
        }
        Ok(unsafe { self.0.value().read() }.into_inner())
    }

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
        if stable.references.load(Ordering::Acquire) & !PLAN_RESERVED != 1 {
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
