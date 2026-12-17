//! Scoped identities and linear admission, lookup and settlement.

use core::{
    fmt::Debug,
    mem,
    num::{NonZeroU32, NonZeroU64},
};

pub(crate) use super::position::{LocalPosition, Outcome, Use, release_reader, retain_reader};
use super::table::{Entries, State, Table};
pub(crate) use super::table::{Entry, GenerationTable, InlineTable, TableStorage};

/// A non-wrapping sequence starts at one. Retention and admission are
/// policies of the caller, independent of this ordering.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Sequence {
    Invalid,
    Past,
    Current,
    Next,
}

impl Sequence {
    pub(crate) fn classify(last: u64, candidate: u64) -> Self {
        match candidate {
            0 => Self::Invalid,
            n if n < last => Self::Past,
            n if n == last => Self::Current,
            n if last.checked_add(1) == Some(n) => Self::Next,
            _ => Self::Invalid,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Slot(u32);

impl Slot {
    pub(crate) const fn new(index: usize) -> Option<Self> {
        if index <= u32::MAX as usize {
            Some(Self(index as u32))
        } else {
            None
        }
    }

    pub(crate) fn index(self) -> usize {
        usize::try_from(self.0).expect("issued slot fits the machine")
    }
}

impl From<Slot> for usize {
    fn from(slot: Slot) -> Self {
        slot.index()
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct Generation(NonZeroU32);

impl Generation {
    pub(crate) const FIRST: Self = Self(NonZeroU32::MIN);
    pub(crate) const LAST: Self = Self(NonZeroU32::MAX);

    pub(crate) fn next(previous: Option<Self>) -> Option<Self> {
        match previous {
            Some(previous) => previous.0.checked_add(1).map(Self),
            None => Some(Self::FIRST),
        }
    }

    pub(crate) fn exhausted(self) -> bool {
        self == Self::LAST
    }
}

impl From<Generation> for NonZeroU32 {
    fn from(generation: Generation) -> Self {
        generation.0
    }
}

impl From<Generation> for core::num::NonZeroU64 {
    fn from(generation: Generation) -> Self {
        generation.0.into()
    }
}

impl TryFrom<core::num::NonZeroU64> for Generation {
    type Error = core::num::TryFromIntError;

    fn try_from(generation: core::num::NonZeroU64) -> Result<Self, Self::Error> {
        NonZeroU32::try_from(generation).map(Self)
    }
}

/// These two identity formats have different exhaustion boundaries.
/// A local clock or wait set must keep its machine-word position and
/// nonzero 64-bit generation. Compact coordinates retain both 32-bit limits.
pub(crate) trait Stamp: Copy + Eq + Debug {
    type Index: Copy + Eq + Debug + Into<usize>;
    const LAST: Self;
    fn position(index: usize) -> Option<Self::Index>;
    fn next(previous: Option<Self>) -> Option<Self>;
}

impl Stamp for Generation {
    type Index = Slot;
    const LAST: Self = Generation::LAST;
    fn position(index: usize) -> Option<Self::Index> {
        Slot::new(index)
    }
    fn next(previous: Option<Self>) -> Option<Self> {
        Generation::next(previous)
    }
}

impl Stamp for NonZeroU64 {
    type Index = usize;
    const LAST: Self = NonZeroU64::MAX;
    fn position(index: usize) -> Option<Self::Index> {
        Some(index)
    }
    fn next(previous: Option<Self>) -> Option<Self> {
        match previous {
            Some(last) => last.checked_add(1),
            None => Some(NonZeroU64::MIN),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Key<Scope, G: Stamp = Generation> {
    scope: Scope,
    slot: G::Index,
    generation: G,
}

impl<Scope: Copy, G: Stamp> Key<Scope, G> {
    pub(crate) const fn new(scope: Scope, slot: G::Index, generation: G) -> Self {
        Self {
            scope,
            slot,
            generation,
        }
    }

    /// The owner must validate the original namespace, or keep it with
    /// this local position when storing a result past that owner's exit.
    pub(crate) fn local(self) -> Key<(), G> {
        Key::new((), self.slot, self.generation)
    }

    pub(crate) fn scope(self) -> Scope {
        self.scope
    }

    pub(crate) fn slot(self) -> G::Index {
        self.slot
    }

    pub(crate) fn generation(self) -> G {
        self.generation
    }
}

impl<G: Stamp> Key<(), G> {
    /// Attach the namespace established by the enclosing owner. A local
    /// position alone is never evidence that the caller holds that owner.
    pub(crate) fn in_scope<S: Copy>(self, scope: S) -> Key<S, G> {
        Key::new(scope, self.slot, self.generation)
    }
}

#[derive(Debug)]
#[must_use = "the owner must publish or cancel this reservation"]
pub(crate) struct Reservation<Scope, G: Stamp = Generation>(pub(super) Key<Scope, G>);

impl<Scope: Copy, G: Stamp> Reservation<Scope, G> {
    pub(crate) fn key(&self) -> Key<Scope, G> {
        self.0
    }
}

#[derive(Debug)]
#[must_use = "the owner must settle and release this slot"]
pub(crate) struct Reclamation<Scope, G: Stamp = Generation>(pub(super) Key<Scope, G>);

impl<Scope: Copy, G: Stamp> Reclamation<Scope, G> {
    pub(crate) fn key(&self) -> Key<Scope, G> {
        self.0
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum InitializeError {
    Capacity,
    UsedStorage,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum ReserveError {
    Capacity,
    IdentityExhausted,
    OutputOccupied,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum KeyError {
    WrongScope,
    OutsideTable,
    Stale,
    WrongState,
}

impl<'storage, Scope: Copy + Eq, T> GenerationTable<'storage, Scope, T> {
    /// Use freshly supplied storage and the actual table owner's namespace.
    /// The owner constructs its scope once and keeps it distinct from all
    /// other interpretable tables of this type, including retired instances.
    /// The typed slice already establishes storage length, layout and alignment.
    /// The owner initializes each slot with `Entry::EMPTY` before construction.
    pub(crate) fn new(
        scope: Scope,
        entries: &'storage mut [Entry<T>],
    ) -> Result<Self, InitializeError> {
        if Slot::new(entries.len().saturating_sub(1)).is_none() {
            return Err(InitializeError::Capacity);
        }
        if entries.iter().any(|entry| entry.generation.is_some()) {
            return Err(InitializeError::UsedStorage);
        }
        let free = Self::link(entries);
        Ok(Self {
            scope,
            entries,
            free,
            occupied: 0,
        })
    }
}

impl<T, const N: usize> InlineTable<T, N> {
    /// A queue must support static construction before it has an identity.
    /// Link the original storage once; owner recreation retains generations.
    pub(crate) const fn inline() -> Self {
        let mut entries = [const { Entry::EMPTY }; N];
        let free = Self::link(&mut entries);
        Self {
            scope: (),
            entries,
            free,
            occupied: 0,
        }
    }
}

impl<Scope: Copy + Eq, T, Storage: Entries<Record = T>> Table<Scope, Storage> {
    const fn link(entries: &mut [Entry<T>]) -> Option<Slot> {
        let mut head = None;
        let mut index = entries.len();
        while index > 0 {
            index -= 1;
            let State::Free { next } = &mut entries[index].state else {
                panic!("fresh generation storage");
            };
            *next = head;
            head = Slot::new(index);
        }
        head
    }
}

impl<T, const N: usize> InlineTable<T, N, NonZeroU64> {
    /// The wide format admits every array position without narrowing.
    pub(crate) const fn wide() -> Self {
        let mut entries = [const { Entry::<T, NonZeroU64>::EMPTY }; N];
        let mut free = None;
        let mut index = N;
        while index > 0 {
            index -= 1;
            let State::Free { next } = &mut entries[index].state else {
                panic!("fresh generation storage");
            };
            *next = free;
            free = Some(index);
        }
        Self {
            scope: (),
            entries,
            free,
            occupied: 0,
        }
    }
}

impl<Scope: Copy + Eq, T, G: Stamp, Storage: Entries<G, Record = T>> Table<Scope, Storage, G> {
    /// Local namespace for index lookups. Owners still check the original
    /// external identity before accepting a record.
    pub(crate) fn scope(&self) -> Scope {
        self.scope
    }

    /// Reuse settled storage only by advancing its original namespace.
    /// Unrelated or earlier scopes must not compare greater.
    pub(crate) fn advance_empty_scope(&mut self, scope: Scope) -> Result<(), InitializeError>
    where
        Scope: PartialOrd,
    {
        if scope.partial_cmp(&self.scope) != Some(core::cmp::Ordering::Greater) || !self.is_empty()
        {
            return Err(InitializeError::UsedStorage);
        }
        let entries = self.entries.as_mut();
        let mut free = None;
        for (index, entry) in entries.iter_mut().enumerate().rev() {
            *entry = Entry {
                generation: None,
                state: State::Free { next: free },
            };
            free = Some(G::position(index).expect("table capacity checked"));
        }
        self.free = free;
        self.scope = scope;
        Ok(())
    }

    pub(crate) fn reserve(&mut self) -> Result<Reservation<Scope, G>, ReserveError> {
        let slot = self.free.ok_or_else(|| self.unavailable())?;
        Ok(self.reserve_front(slot))
    }

    /// Observe the exact next identity while the original protection stays
    /// held. No reservation is consumed until the caller commits.
    pub(crate) fn next_key(&self) -> Result<Key<Scope, G>, ReserveError> {
        let slot = self.free.ok_or_else(|| self.unavailable())?;
        let (_, generation) = self.free_entry(slot);
        Ok(Key::new(self.scope, slot, generation))
    }

    /// Publish a preflighted position under uninterrupted owner protection.
    /// The free head must still be exactly the observed key. No private
    /// reservation crosses the operation or survives an assertion failure.
    pub(crate) fn publish_next(&mut self, key: Key<Scope, G>, value: T) {
        assert!(self.next_key() == Ok(key), "preflighted position");
        let reservation = self.reserve_front(key.slot());
        assert!(self.publish(reservation, value).is_ok());
    }

    /// Observe available slots under the current protection without claiming any.
    pub(crate) fn check_reserve(&self, count: usize) -> Result<(), ReserveError> {
        if count > self.entries.as_ref().len() {
            return Err(ReserveError::Capacity);
        }
        let mut front = self.free;
        for _ in 0..count {
            let slot = front.ok_or_else(|| self.unavailable())?;
            (front, _) = self.free_entry(slot);
        }
        Ok(())
    }

    /// An owner can preflight multiple tables and their outputs while holding
    /// the same joint protection across the checks and commits.
    pub(crate) fn check_reserve_many(
        &self,
        output: &[Option<Reservation<Scope, G>>],
    ) -> Result<(), ReserveError> {
        self.check_reserve(output.len())?;
        if output.iter().any(Option::is_some) {
            return Err(ReserveError::OutputOccupied);
        }
        Ok(())
    }

    pub(crate) fn reserve_many(
        &mut self,
        output: &mut [Option<Reservation<Scope, G>>],
    ) -> Result<(), ReserveError> {
        self.check_reserve_many(output)?;
        for place in output {
            let slot = self.free.expect("all slots checked in this borrow");
            *place = Some(self.reserve_front(slot));
        }
        Ok(())
    }

    pub(crate) fn publish(
        &mut self,
        reservation: Reservation<Scope, G>,
        value: T,
    ) -> Result<Key<Scope, G>, (Reservation<Scope, G>, T, KeyError)> {
        let key = reservation.key();
        match self.locate(key) {
            Ok(index) if matches!(self.entries.as_ref()[index].state, State::Reserved) => {
                self.entries.as_mut()[index].state = State::Published(value);
                Ok(key)
            }
            Ok(_) => Err((reservation, value, KeyError::WrongState)),
            Err(reason) => Err((reservation, value, reason)),
        }
    }

    // Allocator publishes its business-phase reservation immediately. Owners
    // with private identity preparation can still cancel before publication.
    #[allow(dead_code)]
    pub(crate) fn cancel(
        &mut self,
        reservation: Reservation<Scope, G>,
    ) -> Result<Reclamation<Scope, G>, (Reservation<Scope, G>, KeyError)> {
        let key = reservation.key();
        match self.locate(key) {
            Ok(index) if matches!(self.entries.as_ref()[index].state, State::Reserved) => {
                self.entries.as_mut()[index].state = State::Reclaiming;
                Ok(Reclamation(key))
            }
            Ok(_) => Err((reservation, KeyError::WrongState)),
            Err(reason) => Err((reservation, reason)),
        }
    }

    pub(crate) fn get(&self, key: Key<Scope, G>) -> Option<&T> {
        let index = self.locate(key).ok()?;
        match &self.entries.as_ref()[index].state {
            State::Published(value) => Some(value),
            _ => None,
        }
    }

    /// Count all positions from successful reserve to final release.
    /// Only owners without cross-Turn reservations or deferred returns
    /// can also use this as the number of published records between Turns.
    pub(crate) fn occupied(&self) -> usize {
        self.occupied
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.occupied == 0
    }

    pub(crate) fn capacity(&self) -> usize {
        self.entries.as_ref().len()
    }

    pub(crate) fn published_at(&self, index: usize) -> Option<(Key<Scope, G>, &T)> {
        let entry = self.entries.as_ref().get(index)?;
        let State::Published(value) = &entry.state else {
            return None;
        };
        let generation = entry.generation.expect("published slots have a generation");
        let slot = G::position(index).expect("table capacity checked");
        Some((Key::new(self.scope, slot, generation), value))
    }

    pub(crate) fn get_mut(&mut self, key: Key<Scope, G>) -> Option<&mut T> {
        let index = self.locate(key).ok()?;
        self.published_at_mut(index)
    }

    /// Repair an owner's live index under uninterrupted protection.
    /// A stored or external candidate must first validate its entire key.
    pub(crate) fn published_at_mut(&mut self, index: usize) -> Option<&mut T> {
        match &mut self.entries.as_mut().get_mut(index)?.state {
            State::Published(value) => Some(value),
            _ => None,
        }
    }

    /// Close ordinary lookup. The entry retains the original value and duties.
    pub(crate) fn detach(&mut self, key: Key<Scope, G>) -> Result<(), KeyError> {
        let index = self.locate(key)?;
        let state = &mut self.entries.as_mut()[index].state;
        if !matches!(state, State::Published(_)) {
            return Err(KeyError::WrongState);
        }
        let State::Published(value) = mem::replace(state, State::Reclaiming) else {
            unreachable!("validated published entry");
        };
        *state = State::Detached(value);
        Ok(())
    }

    /// The owner checks that external borrowers are gone and can take over the
    /// value. Fixed objects with external borrows must use a stable locator as T.
    pub(crate) fn reclaim(
        &mut self,
        key: Key<Scope, G>,
    ) -> Result<(Reclamation<Scope, G>, T), KeyError> {
        let index = self.locate(key)?;
        let state = &mut self.entries.as_mut()[index].state;
        if !matches!(state, State::Detached(_)) {
            return Err(KeyError::WrongState);
        }
        let State::Detached(value) = mem::replace(state, State::Reclaiming) else {
            unreachable!("validated detached entry");
        };
        Ok((Reclamation(key), value))
    }

    /// For an already settled record, close lookup and return its position
    /// in one uninterrupted owner operation. An asynchronous exit must use
    /// detach, reclaim and release separately.
    pub(crate) fn remove_settled(&mut self, key: Key<Scope, G>) -> Result<T, KeyError> {
        self.detach(key)?;
        let (duty, record) = self.reclaim(key).expect("just detached");
        assert!(self.release(duty).is_ok(), "original settled position");
        Ok(record)
    }

    /// Release after the owner settles the original preparation or object.
    pub(crate) fn release(
        &mut self,
        reclamation: Reclamation<Scope, G>,
    ) -> Result<(), (Reclamation<Scope, G>, KeyError)> {
        let key = reclamation.key();
        let index = match self.locate(key) {
            Ok(index) => index,
            Err(reason) => return Err((reclamation, reason)),
        };
        let entry = &mut self.entries.as_mut()[index];
        if !matches!(entry.state, State::Reclaiming) {
            return Err((reclamation, KeyError::WrongState));
        }
        self.occupied = self.occupied.checked_sub(1).expect("original position");
        if key.generation() == G::LAST {
            entry.state = State::Retired;
        } else {
            entry.state = State::Free { next: self.free };
            self.free = Some(key.slot());
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/utils/identity/mod.rs"]
mod tests;
