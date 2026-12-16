//! Stable, prepaid FIFO positions and their mutually exclusive free chain.

use crate::utils::identity::treaty::{Generation, Key, Slot};

use super::{Error, Message, QueueId};

struct Position {
    generation: Option<Generation>,
    state: PositionState,
}

enum PositionState {
    Free {
        next: Option<Slot>,
    },
    Occupied {
        previous: Option<Slot>,
        next: Option<Slot>,
        bytes: usize,
        message: Message,
    },
    Retired,
}

pub(super) struct Positions<const N: usize> {
    entries: [Position; N],
    free: Option<Slot>,
    first: Option<Slot>,
    last: Option<Slot>,
    retired: usize,
}

impl<const N: usize> Positions<N> {
    pub(super) const fn new() -> Self {
        Self {
            entries: [const {
                Position {
                    generation: None,
                    state: PositionState::Free { next: None },
                }
            }; N],
            free: None,
            first: None,
            last: None,
            retired: 0,
        }
    }

    /// Initialize fresh resident material once; recreation retains history.
    pub(super) fn initialize(&mut self) {
        assert!(self.is_empty() && self.free.is_none() && self.retired == 0);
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
            return if self.retired == N {
                Err(Error::IdentityExhausted)
            } else {
                Ok(None)
            };
        };
        let position = &self.entries[slot.index()];
        assert!(matches!(position.state, PositionState::Free { .. }));
        let generation = Generation::next(position.generation).expect("free slot has a successor");
        Ok(Some((slot, generation)))
    }

    pub(super) fn append(
        &mut self,
        slot: Slot,
        generation: Generation,
        bytes: usize,
        message: Message,
    ) {
        assert_eq!(self.candidate(), Ok(Some((slot, generation))));
        let position = &mut self.entries[slot.index()];
        let PositionState::Free { next } = position.state else {
            unreachable!("original free position");
        };
        self.free = next;
        let previous = self.last.replace(slot);
        position.generation = Some(generation);
        position.state = PositionState::Occupied {
            previous,
            next: None,
            bytes,
            message,
        };
        if let Some(previous) = previous {
            let PositionState::Occupied { next, .. } = &mut self.entries[previous.index()].state
            else {
                unreachable!("original FIFO tail");
            };
            assert!(next.is_none());
            *next = Some(slot);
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
        let PositionState::Occupied { message, .. } = &position.state else {
            return None;
        };
        Some((
            self.key(id, Slot::new(index).expect("admitted capacity")),
            message,
        ))
    }

    fn original(&self, key: Key<QueueId>) -> Result<&Position, Error> {
        let position = self.entries.get(key.slot().index()).ok_or(Error::Gone)?;
        if position.generation != Some(key.generation())
            || !matches!(position.state, PositionState::Occupied { .. })
        {
            return Err(Error::Gone);
        }
        Ok(position)
    }

    pub(super) fn get(&self, key: Key<QueueId>) -> Result<(usize, &Message), Error> {
        let PositionState::Occupied { bytes, message, .. } = &self.original(key)?.state else {
            unreachable!("checked occupied position");
        };
        Ok((*bytes, message))
    }

    /// Borrow only the original entry. FIFO links and its byte charge stay fixed.
    pub(super) fn entry_mut(&mut self, key: Key<QueueId>) -> (usize, &mut Message) {
        let position = &mut self.entries[key.slot().index()];
        assert_eq!(position.generation, Some(key.generation()));
        let PositionState::Occupied { bytes, message, .. } = &mut position.state else {
            unreachable!("preflighted occupied position");
        };
        (*bytes, message)
    }

    /// Unlink the exact original position without moving any other message.
    pub(super) fn remove(&mut self, key: Key<QueueId>) -> usize {
        let slot = key.slot();
        let PositionState::Occupied {
            previous,
            next,
            bytes,
            ..
        } = &self.original(key).expect("original FIFO position").state
        else {
            unreachable!("checked occupied position");
        };
        let (previous, next, bytes) = (*previous, *next, *bytes);
        if let Some(previous) = previous {
            let PositionState::Occupied { next: link, .. } =
                &mut self.entries[previous.index()].state
            else {
                unreachable!("original predecessor");
            };
            assert_eq!(*link, Some(slot));
            *link = next;
        } else {
            assert_eq!(self.first, Some(slot));
            self.first = next;
        }
        if let Some(next) = next {
            let PositionState::Occupied { previous: link, .. } =
                &mut self.entries[next.index()].state
            else {
                unreachable!("original successor");
            };
            assert_eq!(*link, Some(slot));
            *link = previous;
        } else {
            assert_eq!(self.last, Some(slot));
            self.last = previous;
        }
        self.entries[slot.index()].state = if key.generation().exhausted() {
            self.retired += 1;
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
