//! Storage and private free-chain accounting for fixed identity slots.

use super::treaty::{Generation, Key, KeyError, Reservation, ReserveError, Stamp};

pub(super) enum State<T, I> {
    // An unissued suffix is linked implicitly in address order. A
    // returned position instead remembers the entire previous free head.
    Free { next: Option<I> },
    Reserved,
    Published(T),
    Detached(T),
    Reclaiming,
    Retired,
}

/// Caller-provided slot storage. Generation zero is never issued as a key.
pub(crate) struct Entry<T, G: Stamp = Generation> {
    pub(super) generation: Option<G>,
    pub(super) state: State<T, G::Index>,
}

impl<T, G: Stamp> Entry<T, G> {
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
pub(crate) trait Entries<G: Stamp = Generation>:
    AsRef<[Entry<Self::Record, G>]> + AsMut<[Entry<Self::Record, G>]>
{
    type Record;
}

impl<T> Entries for &mut [Entry<T>] {
    type Record = T;
}

impl<T, const N: usize, G: Stamp> Entries<G> for [Entry<T, G>; N] {
    type Record = T;
}

pub(crate) type GenerationTable<'storage, Scope, T> = Table<Scope, &'storage mut [Entry<T>]>;
pub(crate) type InlineTable<T, const N: usize, G = Generation> = Table<(), [Entry<T, G>; N], G>;

/// Fixed identity slots under the actual owner's protection. The owner retains
/// the preparation and settlement obligations associated with linear tokens.
pub(crate) struct Table<Scope, Storage, G: Stamp = Generation> {
    pub(super) scope: Scope,
    pub(super) entries: Storage,
    pub(super) free: Option<G::Index>,
    // Reserved through Reclaiming, including positions outside lookup.
    pub(super) occupied: usize,
}

impl<Scope: Copy + Eq, G: Stamp, Storage: Entries<G>> Table<Scope, Storage, G> {
    pub(super) fn locate(&self, key: Key<Scope, G>) -> Result<usize, KeyError> {
        if self.scope != key.scope() {
            return Err(KeyError::WrongScope);
        }
        let index = key.slot().into();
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

    pub(super) fn free_entry(&self, slot: G::Index) -> (Option<G::Index>, G) {
        let index = slot.into();
        let entries = self.entries.as_ref();
        let entry = &entries[index];
        let State::Free { next } = entry.state else {
            unreachable!("free chain contains only Free entries");
        };
        let next = if entry.generation.is_none() && index + 1 < entries.len() {
            Some(G::position(index + 1).expect("table capacity checked"))
        } else {
            next
        };
        let generation = G::next(entry.generation).expect("exhausted slots are retired at release");
        (next, generation)
    }

    pub(super) fn reserve_front(&mut self, slot: G::Index) -> Reservation<Scope, G> {
        let (next, generation) = self.free_entry(slot);
        self.entries.as_mut()[Into::<usize>::into(slot)] = Entry {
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
