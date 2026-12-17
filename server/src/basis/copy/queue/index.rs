//! Stable, prepaid FIFO positions and their mutually exclusive free chain.

use crate::utils::identity::treaty::{Generation, Key, LocalPosition, Slot};

use super::{Error, Message, QueueId};

type Position = LocalPosition<PositionState>;

enum PositionState {
    Free { next: Option<Slot> },
    Occupied(Entry),
    Retired,
}

struct Entry {
    previous: Option<Slot>,
    next: Option<Slot>,
    message: Message,
}

pub(super) struct Positions<const N: usize> {
    entries: [Position; N],
    free: Option<Slot>,
    first: Option<Slot>,
    last: Option<Slot>,
}

impl<const N: usize> Positions<N> {
    pub(super) const fn new() -> Self {
        Self {
            entries: [const {
                Position {
                    generation: None,
                    audience: (),
                    state: PositionState::Free { next: None },
                }
            }; N],
            free: None,
            first: None,
            last: None,
        }
    }

    /// Initialize fresh resident material once; recreation retains history.
    pub(super) fn initialize(&mut self) {
        assert!(self.is_empty() && self.free.is_none());
        for (index, position) in self.entries.iter_mut().enumerate().rev() {
            assert!(position.generation.is_none());
            position.state = PositionState::Free { next: self.free };
            self.free = Some(Slot::new(index).expect("admitted capacity"));
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.first.is_none() && self.last.is_none()
    }

    pub(super) fn candidate(&self) -> Result<Option<(Slot, Generation)>, Error> {
        let Some(slot) = self.free else {
            // Every initialized position belongs to the free chain, the
            // FIFO or neither (retired). Only two empty chains prove exhaustion.
            return if self.is_empty() {
                Err(Error::IdentityExhausted)
            } else {
                Ok(None)
            };
        };
        let position = &self.entries[slot.index()];
        assert!(matches!(position.state, PositionState::Free { .. }));
        let generation = position
            .next_generation()
            .expect("free slot has a successor");
        Ok(Some((slot, generation)))
    }

    pub(super) fn append(&mut self, slot: Slot, generation: Generation, message: Message) {
        assert_eq!(self.free, Some(slot));
        let position = &mut self.entries[slot.index()];
        let PositionState::Free { next } = position.state else {
            unreachable!("original free position");
        };
        let previous = self.last;
        position.advance(
            generation,
            PositionState::Occupied(Entry {
                previous,
                next: None,
                message,
            }),
        );
        self.free = next;
        self.last = Some(slot);
        if let Some(previous) = previous {
            let tail = self.occupied_mut(previous);
            assert!(tail.next.is_none());
            tail.next = Some(slot);
        } else {
            assert!(self.first.replace(slot).is_none());
        }
    }

    pub(super) fn front(&self, id: QueueId) -> Option<Key<QueueId>> {
        self.first.map(|slot| self.key(id, slot))
    }

    fn key(&self, id: QueueId, slot: Slot) -> Key<QueueId> {
        Key::new(
            id,
            slot,
            self.entries[slot.index()]
                .generation
                .expect("occupied slot"),
        )
    }

    pub(super) fn at(&self, id: QueueId, index: usize) -> Option<(Key<QueueId>, &Message)> {
        let position = self.entries.get(index)?;
        let PositionState::Occupied(entry) = &position.state else {
            return None;
        };
        Some((
            self.key(id, Slot::new(index).expect("admitted capacity")),
            &entry.message,
        ))
    }

    fn original(&self, key: Key<QueueId>) -> Result<&Entry, Error> {
        let position = self.entries.get(key.slot().index()).ok_or(Error::Gone)?;
        match &position.state {
            PositionState::Occupied(entry) if position.generation == Some(key.generation()) => {
                Ok(entry)
            }
            _ => Err(Error::Gone),
        }
    }

    fn occupied_mut(&mut self, slot: Slot) -> &mut Entry {
        let PositionState::Occupied(entry) = &mut self.entries[slot.index()].state else {
            unreachable!("original FIFO member");
        };
        entry
    }

    pub(super) fn get(&self, key: Key<QueueId>) -> Result<&Message, Error> {
        Ok(&self.original(key)?.message)
    }

    /// Borrow only the original entry. FIFO links and its byte charge stay fixed.
    pub(super) fn entry_mut(&mut self, key: Key<QueueId>) -> &mut Message {
        assert_eq!(
            self.entries[key.slot().index()].generation,
            Some(key.generation())
        );
        &mut self.occupied_mut(key.slot()).message
    }

    /// Unlink the exact original position without moving any other message.
    pub(super) fn remove(&mut self, key: Key<QueueId>) -> usize {
        let slot = key.slot();
        let original = self.original(key).expect("original FIFO position");
        let (previous, next, bytes) = (original.previous, original.next, original.message.length());
        if let Some(previous) = previous {
            let predecessor = self.occupied_mut(previous);
            assert_eq!(predecessor.next, Some(slot));
            predecessor.next = next;
        } else {
            assert_eq!(self.first, Some(slot));
            self.first = next;
        }
        if let Some(next) = next {
            let successor = self.occupied_mut(next);
            assert_eq!(successor.previous, Some(slot));
            successor.previous = previous;
        } else {
            assert_eq!(self.last, Some(slot));
            self.last = previous;
        }
        self.entries[slot.index()].state = if key.generation().exhausted() {
            PositionState::Retired
        } else {
            PositionState::Free {
                next: self.free.replace(slot),
            }
        };
        bytes
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/copy/index.rs"]
mod tests;
