//! Storage and private free-chain accounting for fixed identity slots.

use super::treaty::{Generation, Key, KeyError, Reservation, ReserveError, Slot};

pub(super) enum State<T> {
    Free { next: Option<Slot> },
    Reserved,
    Published(T),
    Detached(T),
    Reclaiming,
    Retired,
}

/// Caller-provided slot storage. Generation zero is never issued as a key.
pub(crate) struct Entry<T> {
    pub(super) generation: Option<Generation>,
    pub(super) state: State<T>,
}

impl<T> Entry<T> {
    pub(crate) const EMPTY: Self = Self {
        generation: None,
        state: State::Free { next: None },
    };
}

/// An opaque supply of empty positions. Owners expose concrete aliases
/// whose payload type fixes which table may consume the storage. Only the
/// owner can initialize a table or access an individual record.
pub struct TableStorage<T, const N: usize>([Entry<T>; N]);

impl<T, const N: usize> TableStorage<T, N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }

    pub(crate) fn table<Scope: Copy + Eq>(
        &mut self,
        scope: Scope,
    ) -> Result<GenerationTable<'_, Scope, T>, super::treaty::InitializeError> {
        GenerationTable::new(scope, &mut self.0)
    }
}

impl<T, const N: usize> Default for TableStorage<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// One generation and free-chain policy for a supplied slice or an
/// owner's resident array. Neither form allocates or stores a discriminator.
pub(crate) trait Entries:
    AsRef<[Entry<Self::Record>]> + AsMut<[Entry<Self::Record>]>
{
    type Record;
}

impl<T> Entries for &mut [Entry<T>] {
    type Record = T;
}

impl<T, const N: usize> Entries for [Entry<T>; N] {
    type Record = T;
}

pub(crate) type GenerationTable<'storage, Scope, T> = Table<Scope, &'storage mut [Entry<T>]>;
pub(crate) type InlineTable<T, const N: usize> = Table<(), [Entry<T>; N]>;

/// Fixed identity slots under the actual owner's protection. The owner retains
/// the preparation and settlement obligations associated with linear tokens.
pub(crate) struct Table<Scope, Storage> {
    pub(super) scope: Scope,
    pub(super) entries: Storage,
    pub(super) free: Option<Slot>,
    // Reserved through Reclaiming, including positions outside lookup.
    pub(super) occupied: usize,
}

impl<Scope: Copy + Eq, Storage: Entries> Table<Scope, Storage> {
    pub(super) fn locate(&self, key: Key<Scope>) -> Result<usize, KeyError> {
        if self.scope != key.scope() {
            return Err(KeyError::WrongScope);
        }
        let index = key.slot().index();
        let entry = self
            .entries
            .as_ref()
            .get(index)
            .ok_or(KeyError::OutsideTable)?;
        if entry.generation != Some(key.generation()) {
            return Err(KeyError::Stale);
        }
        Ok(index)
    }

    pub(super) fn free_entry(&self, slot: Slot) -> (Option<Slot>, Generation) {
        let entry = &self.entries.as_ref()[slot.index()];
        let State::Free { next } = entry.state else {
            unreachable!("free chain contains only Free entries");
        };
        let generation =
            Generation::next(entry.generation).expect("exhausted slots are retired at release");
        (next, generation)
    }

    pub(super) fn reserve_front(&mut self, slot: Slot) -> Reservation<Scope> {
        let (next, generation) = self.free_entry(slot);
        self.entries.as_mut()[slot.index()] = Entry {
            generation: Some(generation),
            state: State::Reserved,
        };
        self.free = next;
        self.occupied += 1;
        Reservation(Key::new(self.scope, slot, generation))
    }

    pub(super) fn unavailable(&self) -> ReserveError {
        // A full table can contain live or reclaimable entries. Exhaustion
        // requires a nonempty table with every slot permanently retired.
        // During a bulk preflight the local cursor may have reached
        // the end even though the actual free chain is nonempty.
        if !self.entries.as_ref().is_empty() && self.free.is_none() && self.occupied == 0 {
            ReserveError::IdentityExhausted
        } else {
            ReserveError::Capacity
        }
    }
}
