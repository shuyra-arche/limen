//! Prepaid Deck–source relationships, protected by the original Nest Turn.

use super::{DeckId, Error};
use crate::{
    basis::{
        nest::{LinkId, State},
        pend::{RegisteredUse, Registration},
    },
    utils::{
        identity::treaty::Slot,
        index::{
            list::Neighbours,
            slots::{Entry, Slots},
        },
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Stage {
    Attached,
    Closing,
}

pub(crate) struct Link {
    pub(crate) id: LinkId,
    pub(crate) stage: Stage,
    grant: Option<RegisteredUse>,
    links: Neighbours<Slot>,
}

impl Link {
    pub(crate) fn grant(&self) -> Option<Registration> {
        self.grant.as_ref().map(RegisteredUse::locator)
    }
}

/// Space for the actual maximum simultaneous source relationships of a Nest.
pub struct LinkStorage<const N: usize>(pub(super) [Entry<Link>; N]);

impl<const N: usize> LinkStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}

impl<const N: usize> Default for LinkStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl Slots<Link> {
    fn close(&mut self, slot: Slot, id: LinkId) -> Result<(), Error> {
        let original = self
            .at_mut(slot)
            .filter(|original| original.id == id)
            .ok_or(Error::Gone)?;
        original.stage = Stage::Closing;
        Ok(())
    }

    pub(super) fn close_all(&mut self, mut cursor: Option<Slot>) {
        while let Some(slot) = cursor {
            let original = &mut self[slot];
            original.stage = Stage::Closing;
            cursor = original.links.next;
        }
    }
}

impl State {
    pub(crate) fn deck_links(
        &self,
        id: DeckId,
    ) -> Result<impl Iterator<Item = (Slot, &Link)>, Error> {
        let mut cursor = self.deck(id)?.links.head();
        let links = &self.decks.links;
        Ok(core::iter::from_fn(move || {
            let slot = cursor?;
            let original = &links[slot];
            cursor = original.links.next;
            Some((slot, original))
        }))
    }

    pub(crate) fn link(&self, id: LinkId) -> Result<(Slot, &Link), Error> {
        self.deck_links(id.deck())?
            .find(|(_, original)| original.id == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn prepare_link(&self) -> Result<Slot, Error> {
        self.decks.links.vacant().ok_or(Error::Capacity)
    }

    pub(crate) fn attach_link(&mut self, slot: Slot, id: LinkId, grant: Option<RegisteredUse>) {
        assert_eq!(self.decks.links.vacant(), Some(slot));
        let deck = self.deck_mut(id.deck()).expect("original Deck");
        let next = deck.links.prepend(slot);
        let bank = &mut self.decks.links;
        let links = Neighbours::insert(bank, slot, None, next, |bank, key| &mut bank[key].links);
        bank.insert(
            slot,
            Link {
                id,
                stage: Stage::Attached,
                grant,
                links,
            },
        );
    }

    pub(crate) fn close_link(&mut self, slot: Slot, id: LinkId) -> Result<(), Error> {
        self.decks.links.close(slot, id)
    }

    /// A single original Link is required before native withdrawal.
    pub(crate) fn sole_link(&self, deck: DeckId, expected: LinkId) -> Result<Option<Slot>, Error> {
        let mut links = self.deck_links(deck)?;
        let Some((slot, link)) = links.next() else {
            return Ok(None);
        };
        if links.next().is_some() {
            return Ok(None);
        }
        if link.id != expected {
            return Err(Error::Gone);
        }
        Ok(Some(slot))
    }

    /// Only the native owner can settle the exact returned Link. A native
    /// offer can return before it was explicitly closed; depart through
    /// Closing in the same Turn, without dropping a live source obligation.
    pub(crate) fn detach_link(&mut self, slot: Slot, id: LinkId) {
        self.close_link(slot, id).expect("original returned Link");
        let links = self.decks.links[slot].links;
        self.deck_mut(id.deck())
            .expect("original Deck")
            .links
            .unlink(slot, links.next);
        let bank = &mut self.decks.links;
        links.unlink(bank, slot, |bank, key| &mut bank[key].links);
        bank.remove(slot);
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
        let deck = DeckId::at(
            key.scope(),
            crate::utils::identity::treaty::Key::new((), key.slot(), key.generation()),
        );
        let (slot, id) = self
            .deck_links(deck)?
            .find_map(|(slot, member)| (member.grant() == Some(grant)).then_some((slot, member.id)))
            .ok_or(Error::Scope)?;
        self.close_link(slot, id)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/nest/link.rs"]
mod tests;
