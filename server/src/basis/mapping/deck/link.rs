//! Prepaid Deck–source relationships, protected by the original Nest Turn.

use super::{DeckId, Error, Phase};
use crate::{
    basis::{
        mapping::{LinkId, Nest, PierId, State},
        pend::{RegisteredUse, Registration},
    },
    utils::{
        identity::treaty::{Generation, Slot},
        index::{list::Neighbours, slots::Supply},
    },
};

pub struct Link {
    // Closing by a discovered slot must reject a different live Deck in
    // constant time. The original Deck cannot leave until this unlink.
    deck: Slot,
    source: PierId,
    generation: Generation,
    // Independent withdrawal can precede closure of the original Deck.
    close_requested: bool,
    grant: Option<RegisteredUse>,
    links: Neighbours<Slot>,
}

impl Link {
    fn id(&self, deck: DeckId) -> LinkId {
        assert_eq!(self.deck, deck.local().slot());
        LinkId {
            deck,
            source: self.source,
            generation: self.generation,
        }
    }

    pub(crate) fn grant(&self) -> Option<Registration> {
        self.grant.as_ref().map(RegisteredUse::locator)
    }
}

/// Space for the actual maximum simultaneous source relationships of a Nest.
pub type LinkStorage<const N: usize> = Supply<Link, N>;

impl State {
    /// A Link cannot change its parent, outlive it or join a closed Deck.
    /// Observe both gates under the same protection without rewriting the
    /// entire Link list when the parent closes. Neither gate proves return.
    pub(crate) fn deck_links(
        &self,
        id: DeckId,
    ) -> Result<impl Iterator<Item = (Slot, LinkId, &Link, bool)>, Error> {
        Ok(self.follow_links(id, self.deck(id)?))
    }

    fn follow_links<'a>(
        &'a self,
        id: DeckId,
        deck: &'a super::Deck,
    ) -> impl Iterator<Item = (Slot, LinkId, &'a Link, bool)> + 'a {
        let closed = deck.phase != Phase::Living;
        let mut cursor = deck.links.head();
        let links = &self.decks.links;
        core::iter::from_fn(move || {
            let slot = cursor?;
            let original = &links[slot];
            cursor = original.links.next;
            Some((
                slot,
                original.id(id),
                original,
                closed || original.close_requested,
            ))
        })
    }

    /// Reject draining owners first. Preserve the exact parent and Deck
    /// gates while the source checks its own generation. A stale source
    /// need not walk the Link list at all.
    pub(crate) fn retained_links(
        &self,
        id: DeckId,
    ) -> Result<(&Nest, Phase, impl Iterator<Item = LinkId> + '_), Error> {
        let parent = self.nest(id.nest())?;
        if parent.phase == Phase::Draining {
            return Err(Error::Shut);
        }
        let deck = self.decks.records.get(id.local()).ok_or(Error::Gone)?;
        if deck.phase == Phase::Draining {
            return Err(Error::Shut);
        }
        let links = self.follow_links(id, deck).map(|(_, link, _, _)| link);
        Ok((parent, deck.phase, links))
    }

    pub(crate) fn link(&self, id: LinkId) -> Result<(Slot, &Link, bool), Error> {
        self.deck_links(id.deck())?
            .find_map(|(slot, original, link, closing)| {
                (original == id).then_some((slot, link, closing))
            })
            .ok_or(Error::Gone)
    }

    pub(crate) fn prepare_link(&self) -> Result<Slot, Error> {
        self.decks.links.vacant().ok_or(Error::Capacity)
    }

    pub(crate) fn attach_link(&mut self, slot: Slot, id: LinkId, grant: Option<RegisteredUse>) {
        assert_eq!(self.decks.links.vacant(), Some(slot));
        let deck = self.deck_mut(id.deck()).expect("original Deck");
        assert_eq!(deck.phase, Phase::Living);
        let next = deck.links.prepend(slot);
        let bank = &mut self.decks.links;
        let links = Neighbours::insert(bank, slot, None, next, |bank, key| &mut bank[key].links);
        bank.insert(
            slot,
            Link {
                deck: id.deck().local().slot(),
                source: id.source(),
                generation: id.generation,
                close_requested: false,
                grant,
                links,
            },
        );
    }

    pub(crate) fn close_link(&mut self, slot: Slot, id: LinkId) -> Result<(), Error> {
        self.deck(id.deck())?;
        let original = self
            .decks
            .links
            .at_mut(slot)
            .filter(|link| {
                link.deck == id.deck().local().slot()
                    && link.source == id.source()
                    && link.generation == id.generation
            })
            .ok_or(Error::Gone)?;
        original.close_requested = true;
        Ok(())
    }

    /// A single original Link is required before native withdrawal.
    pub(crate) fn sole_link(&self, deck: DeckId, expected: LinkId) -> Result<Option<Slot>, Error> {
        let mut links = self.deck_links(deck)?;
        let Some((slot, link, ..)) = links.next() else {
            return Ok(None);
        };
        if links.next().is_some() {
            return Ok(None);
        }
        if link != expected {
            return Err(Error::Gone);
        }
        Ok(Some(slot))
    }

    /// Only the native owner can settle the exact returned Link. A native
    /// offer can return before it was explicitly closed; depart through
    /// Closing in the same Turn, without dropping a live source obligation.
    pub(crate) fn detach_link(&mut self, slot: Slot, id: LinkId) {
        assert!(self.decks.links[slot].grant.is_none());
        let _ = self.detach_grant(slot, id);
    }

    pub(crate) fn detach_grant(&mut self, slot: Slot, id: LinkId) -> Option<RegisteredUse> {
        self.close_link(slot, id).expect("original returned Link");
        let links = self.decks.links[slot].links;
        self.deck_mut(id.deck())
            .expect("original Deck")
            .links
            .unlink(slot, links.next);
        let bank = &mut self.decks.links;
        links.unlink(bank, slot, |bank, key| &mut bank[key].links);
        bank.remove(slot).grant
    }
}

impl DeckId {
    pub(crate) fn link_target(self) -> crate::basis::pend::UseTarget {
        self.target_for::<LinkId>()
    }
}

impl State {
    pub(crate) fn revoke_link(
        &mut self,
        nest: super::NestId,
        target: crate::basis::pend::UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(deck) = DeckId::for_target::<LinkId>(nest, target) else {
            return Ok(false);
        };
        let (slot, id) = self
            .deck_links(deck)?
            .find_map(|(slot, id, member, _)| (member.grant() == Some(grant)).then_some((slot, id)))
            .ok_or(Error::Scope)?;
        self.close_link(slot, id)?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/mapping/link.rs"]
mod tests;
