//! Scoped identities and linear admission, lookup and settlement.

use core::{
    fmt::Debug,
    mem,
    num::{NonZeroU32, NonZeroU64},
};

pub(crate) use super::position::{
    LocalPosition, Location, Outcome, Use, release_reader, retain_reader,
};
use super::table::Entries;
use super::table::State;
pub(crate) use super::table::{
    Entry, GenerationTable, InlineTable, Prepaid, Row, Table, TableStorage,
};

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
    const FIRST_INDEX: Self::Index;
    const MAX_INDEX: usize;
    fn position(index: usize) -> Option<Self::Index>;
    fn next(previous: Option<Self>) -> Option<Self>;
}

impl Stamp for Generation {
    type Index = Slot;
    const LAST: Self = Generation::LAST;
    const FIRST_INDEX: Slot = Slot(0);
    const MAX_INDEX: usize = u32::MAX as usize;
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
    const FIRST_INDEX: usize = 0;
    const MAX_INDEX: usize = usize::MAX;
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

    pub(crate) const fn single(scope: Scope, generation: G) -> Self {
        Self::new(scope, G::FIRST_INDEX, generation)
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

// Both resources are still owned by the caller on every refusal.
type RejectedPublication<Scope, G, T> = (Reservation<Scope, G>, T, KeyError);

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
        Self::from_rows(scope, entries)
    }
}

impl<T, const N: usize, G: Stamp> InlineTable<T, N, G> {
    /// Static construction before the enclosing owner has an identity.
    /// Recreating that owner retains the same positions and generations.
    pub(crate) const fn inline() -> Self {
        assert!(N.saturating_sub(1) <= G::MAX_INDEX);
        Self {
            scope: (),
            entries: [const { Entry::EMPTY }; N],
            free: Self::head(N),
            occupied: 0,
        }
    }
}

impl<Scope: Copy + Eq, T, G: Stamp, Storage: Entries<G, Record = T>> Table<Scope, Storage, G> {
    pub(crate) fn from_rows(scope: Scope, entries: Storage) -> Result<Self, InitializeError> {
        let rows = entries.as_ref();
        if rows.len().saturating_sub(1) > G::MAX_INDEX {
            return Err(InitializeError::Capacity);
        }
        if rows.iter().any(|row| !row.entry().unused()) {
            return Err(InitializeError::UsedStorage);
        }
        let free = Self::head(rows.len());
        Ok(Self {
            scope,
            entries,
            free,
            occupied: 0,
        })
    }

    const fn head(len: usize) -> Option<G::Index> {
        if len == 0 { None } else { Some(G::FIRST_INDEX) }
    }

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
        // First issues consume a prefix in order. Cancel, reclamation and
        // exhaustion all retain the generation. The untouched suffix already
        // represents the implicit free chain of the next scope.
        for row in entries.iter_mut() {
            let entry = row.entry_mut();
            if entry.generation.is_none() {
                break;
            }
            *entry = Entry::EMPTY;
        }
        self.free = Self::head(entries.len());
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

    /// A proposed head or the exact reserved generation can inspect
    /// prepaid capacity. Neither has ordinary publication authority.
    pub(crate) fn prepaid_candidate(
        &self,
        key: Key<Scope, G>,
    ) -> Option<&<Storage::Row as Prepaid>::Supply>
    where
        Storage::Row: Prepaid,
    {
        let row = if self.next_key() == Ok(key) {
            &self.entries.as_ref()[Into::<usize>::into(key.slot())]
        } else {
            let row = &self.entries.as_ref()[self.locate(key).ok()?];
            if !matches!(row.entry().state, State::Reserved) {
                return None;
            }
            row
        };
        Some(row.supply())
    }

    /// Mutate the associated material without exposing the entry itself.
    pub(crate) fn prepaid_mut(
        &mut self,
        key: Key<Scope, G>,
    ) -> Option<&mut <Storage::Row as Prepaid>::Supply>
    where
        Storage::Row: Prepaid,
    {
        let index = self.locate(key).ok()?;
        let row = &mut self.entries.as_mut()[index];
        row.entry_mut().published_mut()?;
        Some(row.supply_mut())
    }

    pub(crate) fn publish(
        &mut self,
        reservation: Reservation<Scope, G>,
        value: T,
    ) -> Result<Key<Scope, G>, RejectedPublication<Scope, G, T>> {
        let key = reservation.key();
        match self.locate(key) {
            Ok(index) if matches!(self.entries.at(index).state, State::Reserved) => {
                self.entries.at_mut(index).state = State::Published(value);
                Ok(key)
            }
            Ok(_) => Err((reservation, value, KeyError::WrongState)),
            Err(reason) => Err((reservation, value, reason)),
        }
    }

    /// Return a private reservation without publishing its value.
    pub(crate) fn cancel(
        &mut self,
        reservation: Reservation<Scope, G>,
    ) -> Result<Reclamation<Scope, G>, (Reservation<Scope, G>, KeyError)> {
        let key = reservation.key();
        match self.locate(key) {
            Ok(index) if matches!(self.entries.at(index).state, State::Reserved) => {
                self.entries.at_mut(index).state = State::Reclaiming;
                Ok(Reclamation(key))
            }
            Ok(_) => Err((reservation, KeyError::WrongState)),
            Err(reason) => Err((reservation, reason)),
        }
    }

    pub(crate) fn get(&self, key: Key<Scope, G>) -> Option<&T> {
        let index = self.locate(key).ok()?;
        match &self.entries.at(index).state {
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

    /// Fresh positions are first issued in increasing order. The issued
    /// prefix includes holes and retired positions until a change of scope.
    /// This bounds an index walk; only a published entry can supply a key.
    pub(crate) fn issued_at(&self, index: usize) -> bool {
        self.entries
            .as_ref()
            .get(index)
            .is_some_and(|row| row.entry().generation.is_some())
    }

    pub(crate) fn published_at(&self, index: usize) -> Option<(Key<Scope, G>, &T)> {
        let entry = self.entries.as_ref().get(index)?.entry();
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
        self.entries
            .as_mut()
            .get_mut(index)?
            .entry_mut()
            .published_mut()
    }

    /// Close ordinary lookup. The entry retains the original value and duties.
    pub(crate) fn detach(&mut self, key: Key<Scope, G>) -> Result<(), KeyError> {
        let index = self.locate(key)?;
        let state = &mut self.entries.at_mut(index).state;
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
        let state = &mut self.entries.at_mut(index).state;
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
        let entry = self.entries.at_mut(index);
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
