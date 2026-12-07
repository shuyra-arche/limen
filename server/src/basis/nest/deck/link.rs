//! Prepaid Context–source relationships, protected by the original Nest Turn.

use super::{DeckId, Error};
use crate::{
    basis::{
        nest::{LinkId, State},
        pend::{RegisteredUse, Registration},
    },
    metal::identity::treaty::Slot,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Stage {
    Attached,
    Closing,
}

#[derive(Clone, Copy)]
pub(crate) struct Link<Grant = Registration> {
    pub(crate) id: LinkId,
    pub(crate) stage: Stage,
    pub(crate) grant: Option<Grant>,
    previous: Option<Slot>,
    next: Option<Slot>,
}

impl Link<RegisteredUse> {
    fn locator(&self) -> Link {
        Link {
            id: self.id,
            stage: self.stage,
            grant: self.grant.as_ref().map(RegisteredUse::locator),
            previous: self.previous,
            next: self.next,
        }
    }
}

enum Entry {
    Vacant(Option<Slot>),
    Retained(Link<RegisteredUse>),
}

/// Space for the actual maximum simultaneous source relationships of a Nest.
pub struct LinkStorage<const N: usize>([Entry; N]);

impl<const N: usize> LinkStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::Vacant(None) }; N])
    }
}

impl<const N: usize> Default for LinkStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct Links {
    records: &'static mut [Entry],
    vacant: Option<Slot>,
}

impl Links {
    pub(crate) fn new<const N: usize>(storage: &'static mut LinkStorage<N>) -> Result<Self, Error> {
        let mut vacant = None;
        for (index, entry) in storage.0.iter_mut().enumerate().rev() {
            *entry = Entry::Vacant(vacant);
            vacant = Some(Slot::new(index).ok_or(Error::Capacity)?);
        }
        Ok(Self {
            records: &mut storage.0,
            vacant,
        })
    }

    /// A physical directory position alone does not identify an association.
    fn close(&mut self, slot: Slot, id: LinkId) -> Result<(), Error> {
        let Some(Entry::Retained(original)) = self.records.get_mut(slot.index()) else {
            return Err(Error::Gone);
        };
        if original.id != id {
            return Err(Error::Gone);
        }
        original.stage = Stage::Closing;
        Ok(())
    }

    fn original(&self, slot: Slot) -> &Link<RegisteredUse> {
        let Entry::Retained(original) = &self.records[slot.index()] else {
            unreachable!("linked original association");
        };
        original
    }

    fn original_mut(&mut self, slot: Slot) -> &mut Link<RegisteredUse> {
        let Entry::Retained(original) = &mut self.records[slot.index()] else {
            unreachable!("linked original association");
        };
        original
    }
}

impl State {
    pub(crate) fn deck_link_count(&mut self, id: DeckId) -> Result<usize, Error> {
        Ok(self.deck_record(id)?.associations)
    }

    pub(crate) fn deck_links(
        &mut self,
        id: DeckId,
    ) -> Result<impl Iterator<Item = (Slot, Link)>, Error> {
        let mut cursor = self.deck_record(id)?.association_head;
        let associations = &self.contexts.associations;
        Ok(core::iter::from_fn(move || {
            let slot = cursor?;
            let original = associations.original(slot);
            cursor = original.next;
            Some((slot, original.locator()))
        }))
    }

    pub(crate) fn association(&mut self, id: LinkId) -> Result<Link, Error> {
        self.deck_links(id.context())?
            .find_map(|(_, original)| (original.id == id).then_some(original))
            .ok_or(Error::Gone)
    }

    pub(crate) fn prepare_link(&self) -> Result<Slot, Error> {
        self.contexts.associations.vacant.ok_or(Error::Capacity)
    }

    pub(crate) fn attach_link(&mut self, slot: Slot, id: LinkId, grant: Option<RegisteredUse>) {
        assert_eq!(self.contexts.associations.vacant, Some(slot));
        let context = self.deck_record(id.context()).expect("original Context");
        let next = context.association_head.replace(slot);
        context.associations += 1;
        let Entry::Vacant(vacant) = self.contexts.associations.records[slot.index()] else {
            unreachable!("preflighted association slot");
        };
        self.contexts.associations.vacant = vacant;
        self.contexts.associations.records[slot.index()] = Entry::Retained(Link {
            id,
            stage: Stage::Attached,
            grant,
            previous: None,
            next,
        });
        if let Some(next) = next {
            self.contexts.associations.original_mut(next).previous = Some(slot);
        }
    }

    pub(crate) fn close_link(&mut self, slot: Slot, id: LinkId) -> Result<(), Error> {
        self.contexts.associations.close(slot, id)
    }

    pub(crate) fn close_deck_links(&mut self, context: DeckId) -> Result<(), Error> {
        let mut cursor = self.deck_record(context)?.association_head;
        while let Some(slot) = cursor {
            let original = self.contexts.associations.original_mut(slot);
            original.stage = Stage::Closing;
            cursor = original.next;
        }
        Ok(())
    }

    pub(crate) fn link_position(&mut self, id: LinkId) -> Result<Slot, Error> {
        self.deck_links(id.context())?
            .find_map(|(slot, original)| (original.id == id).then_some(slot))
            .ok_or(Error::Gone)
    }

    /// Only the native owner can settle the exact returned Link. A native
    /// offer can return before it was explicitly closed; depart through
    /// Closing in the same Turn, without dropping a live source obligation.
    pub(crate) fn detach_link(&mut self, slot: Slot, id: LinkId) {
        self.close_link(slot, id).expect("original returned Link");
        let original = self.contexts.associations.original(slot).locator();
        let context = self.deck_record(id.context()).expect("original Context");
        context.associations -= 1;
        if original.previous.is_none() {
            assert_eq!(context.association_head, Some(slot));
            context.association_head = original.next;
        }
        if let Some(previous) = original.previous {
            self.contexts.associations.original_mut(previous).next = original.next;
        }
        if let Some(next) = original.next {
            self.contexts.associations.original_mut(next).previous = original.previous;
        }
        self.contexts.associations.records[slot.index()] =
            Entry::Vacant(self.contexts.associations.vacant);
        self.contexts.associations.vacant = Some(slot);
    }
}

impl State {
    pub(crate) fn revoke_link(
        &mut self,
        nest: super::NestId,
        target: crate::basis::pend::UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(key) = nest.use_identity::<LinkId>(target) else {
            return Ok(false);
        };
        let context = DeckId::at(
            key.scope(),
            crate::metal::identity::treaty::Key::new((), key.slot(), key.generation()),
        );
        let (slot, id) = self
            .deck_links(context)?
            .find_map(|(slot, member)| (member.grant == Some(grant)).then_some((slot, member.id)))
            .ok_or(Error::Scope)?;
        self.close_link(slot, id)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/link.rs"]
mod tests;
