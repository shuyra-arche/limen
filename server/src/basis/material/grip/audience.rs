//! The access ceiling and audience selected by the original physical grant.
use super::super::{CareId, Error, Rights, care::usage::ReceiverId};
use crate::utils::identity::treaty::Generation;
use core::num::NonZeroUsize;

use crate::basis::{
    mapping::{DeckId, LinkId, PierId, QualificationId},
    unit::UnitId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConsumerKey {
    contract: core::any::TypeId,
    position: usize,
}

impl ConsumerKey {
    pub(super) fn of<T: 'static>(position: &'static T) -> Self {
        Self {
            contract: core::any::TypeId::of::<T>(),
            position: core::ptr::from_ref(position).addr(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Audience<const N: usize = 1> {
    Direct(ConsumerKey),
    Deck(DeckAudience<N>),
    Care { round: CareId, receiver: ReceiverId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DeckAudience<const N: usize> {
    deck: DeckId,
    qualification: QualificationId,
    selections: [Selection; N],
}

/// Exact image of the supported constructors. A closed source selects
/// any subject. Admitted or enumerated Units require an open source.
/// Only the containing DeckAudience supplies the Deck and qualification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Selection {
    Open,
    Admitted,
    Units(&'static [UnitId]),
    Pier(NonZeroUsize),
    Link(NonZeroUsize, Generation),
    Links(&'static [LinkId]),
}

impl Selection {
    /// Called only after the common Deck and qualification match. Every
    /// element of a prepaid list was checked against both at construction.
    fn covers(self, child: Self) -> bool {
        use Selection::*;
        match (self, child) {
            (Open, _) | (Admitted, Admitted | Units(_)) => true,
            (Units(allowed), Units(selected)) => selected.iter().all(|id| allowed.contains(id)),
            (Pier(parent), Pier(child) | Link(child, _)) => parent == child,
            (Pier(parent), Links(children)) => children.iter().all(|id| parent == id.source.slot),
            (Link(slot, generation), Link(other, stamp)) => slot == other && generation == stamp,
            (Links(parents), Link(slot, generation)) => parents
                .iter()
                .any(|id| id.source.slot == slot && id.generation == generation),
            (Links(parents), Links(children)) => {
                children.iter().all(|child| parents.contains(child))
            }
            _ => false,
        }
    }
}

impl Audience {
    pub(in crate::basis::material) fn pier(self, deck: DeckId) -> Option<PierId> {
        let Self::Deck(audience) = self else {
            return None;
        };
        let slot = match audience.selections[0] {
            Selection::Link(slot, _) | Selection::Pier(slot) => slot,
            _ => return None,
        };
        (audience.deck == deck).then_some(PierId {
            qualification: audience.qualification,
            slot,
        })
    }

    fn selected(deck: DeckId, qualification: QualificationId, selection: Selection) -> Self {
        Self::Deck(DeckAudience {
            deck,
            qualification,
            selections: [selection],
        })
    }

    // A native projection may name the entire admitted source scope,
    // a single permanent source or its exact reservation. A Unit
    // selection or a grant listing alternatives cannot select a device.
    pub(crate) fn is_source_selection(self) -> bool {
        matches!(
            self,
            Self::Deck(DeckAudience {
                selections: [Selection::Open | Selection::Pier(_) | Selection::Link(_, _)],
                ..
            })
        )
    }

    pub(crate) fn qualified_sources(deck: DeckId, scope: QualificationId) -> Self {
        Self::selected(deck, scope, Selection::Open)
    }

    pub(crate) fn selected_source(deck: DeckId, source: PierId) -> Self {
        Self::selected(deck, source.qualification(), Selection::Pier(source.slot))
    }

    pub(crate) fn reserved_source(reservation: LinkId) -> Self {
        Self::selected(
            reservation.deck,
            reservation.source.qualification(),
            Selection::Link(reservation.source.slot, reservation.generation),
        )
    }

    pub(in crate::basis) fn units(
        deck: DeckId,
        qualification: QualificationId,
        members: &'static [UnitId],
    ) -> Result<Self, Error> {
        if members.len() > Spec::MAX_RESERVATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self::selected(
            deck,
            qualification,
            Selection::Units(members),
        ))
    }

    pub(in crate::basis) fn admitted(deck: DeckId, qualification: QualificationId) -> Self {
        Self::selected(deck, qualification, Selection::Admitted)
    }

    pub(in crate::basis) fn selected_units(
        self,
        deck: DeckId,
        qualification: QualificationId,
    ) -> Option<&'static [UnitId]> {
        match self {
            Self::Deck(DeckAudience {
                deck: original,
                qualification: scope,
                selections: [Selection::Units(units)],
            }) if original == deck && scope == qualification => Some(units),
            _ => None,
        }
    }

    pub(in crate::basis::material) fn allows_unit(
        self,
        deck: DeckId,
        qualification: QualificationId,
        unit: UnitId,
    ) -> bool {
        let Self::Deck(audience) = self else {
            return false;
        };
        audience.deck == deck
            && audience.qualification == qualification
            && match audience.selections[0] {
                Selection::Open | Selection::Admitted => true,
                Selection::Units(members) => members.contains(&unit),
                _ => false,
            }
    }

    pub(in crate::basis) fn covers(self, child: Self) -> bool {
        self.pair(child).is_some()
    }

    // Pair the original selections only after proving complete coverage.
    // Direct and maintenance audiences are exact and can only match themselves.
    pub(in crate::basis::material) fn pair(self, target: Self) -> Option<Audience<2>> {
        match (self, target) {
            (Self::Direct(key), _) if self == target => Some(Audience::Direct(key)),
            (Self::Care { round, receiver }, _) if self == target => {
                Some(Audience::Care { round, receiver })
            }
            (Self::Deck(allowed), Self::Deck(actual))
                if allowed.deck == actual.deck
                    && allowed.qualification == actual.qualification
                    && allowed.selections[0].covers(actual.selections[0]) =>
            {
                Some(Audience::Deck(DeckAudience {
                    selections: [allowed.selections[0], actual.selections[0]],
                    deck: allowed.deck,
                    qualification: allowed.qualification,
                }))
            }
            _ => None,
        }
    }
}

impl<const N: usize> Audience<N> {
    pub(crate) fn matches_scope(self, deck: DeckId, qualification: QualificationId) -> bool {
        matches!(
            self,
            Self::Deck(audience)
                if audience.deck == deck && audience.qualification == qualification
        )
    }
}

impl Audience<2> {
    pub(in crate::basis) fn admits_unit(
        &self,
        deck: DeckId,
        qualification: QualificationId,
        unit: UnitId,
    ) -> bool {
        self.members()
            .into_iter()
            .all(|audience| audience.allows_unit(deck, qualification, unit))
    }

    pub(in crate::basis) fn selected_pier(&self, deck: DeckId) -> Option<PierId> {
        self.members()[1].pier(deck)
    }

    pub(in crate::basis) fn admits_pier(
        &self,
        deck: DeckId,
        source: PierId,
        reservation: Option<LinkId>,
    ) -> bool {
        let member = match reservation {
            Some(id) if id.deck == deck && id.source == source => Audience::reserved_source(id),
            Some(_) => return false,
            None => Audience::selected_source(deck, source),
        };
        self.members()
            .into_iter()
            .all(|audience| audience.covers(member))
    }

    pub(in crate::basis) fn members(self) -> [Audience; 2] {
        match self {
            Self::Deck(scope) => scope
                .selections
                .map(|selection| Audience::selected(scope.deck, scope.qualification, selection)),
            Self::Direct(key) => [Audience::Direct(key); 2],
            Self::Care { round, receiver } => [Audience::Care { round, receiver }; 2],
        }
    }
}

/// Scope selected by the original physical access issuer. An explicit
/// View admission request permits the eligible members of one exact Deck
/// to use these bytes under the supplied rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spec {
    pub(in crate::basis::material) rights: Rights,
    pub(in crate::basis::material) audience: Option<Audience>,
}

impl From<Rights> for Spec {
    /// A byte access without any View audience.
    fn from(rights: Rights) -> Self {
        Self {
            rights,
            audience: None,
        }
    }
}

impl Spec {
    /// Authorize one separately qualified source in this exact Deck.
    /// The resulting access remains restricted to that source position.
    pub fn for_pier(deck: DeckId, source: PierId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::selected_source(deck, source)),
        }
    }

    /// Permit present and future sources within the original Deck and
    /// qualification scope. Each source must still pass its actual admission.
    pub fn for_qualified_piers(
        deck: DeckId,
        qualification: QualificationId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::qualified_sources(deck, qualification)),
        }
    }

    /// Authorize exactly these Unit generations, including an empty population.
    pub fn for_units(
        deck: DeckId,
        qualification: QualificationId,
        members: &'static [UnitId],
        rights: Rights,
    ) -> Result<Self, Error> {
        Ok(Self {
            rights,
            audience: Some(Audience::units(deck, qualification, members)?),
        })
    }

    pub const MAX_RESERVATIONS: usize = 8;

    /// The immutable caller-paid list names exact, previously reserved associations.
    pub fn for_reservations(
        deck: DeckId,
        qualification: QualificationId,
        members: &'static [LinkId],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.is_empty()
            || members.len() > Self::MAX_RESERVATIONS
            || members
                .iter()
                .any(|m| m.deck != deck || m.source.qualification() != qualification)
        {
            return Err(Error::Scope);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::selected(
                deck,
                qualification,
                Selection::Links(members),
            )),
        })
    }

    pub fn narrow(self, child: Self) -> Result<Self, Error> {
        if self.rights.covers(child.rights)
            && match (self.audience, child.audience) {
                (Some(parent), Some(child)) => parent.covers(child),
                (None, None) => true,
                _ => false,
            }
        {
            Ok(child)
        } else {
            Err(Error::Scope)
        }
    }

    pub fn for_admitted(deck: DeckId, qualification: QualificationId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::admitted(deck, qualification)),
        }
    }
}

impl Spec {
    pub(in crate::basis) fn for_maintenance(
        round: CareId,
        receiver: ReceiverId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::Care { round, receiver }),
        }
    }

    pub(crate) fn for_direct<T: 'static>(owner: &'static T, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::Direct(ConsumerKey::of(owner))),
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/material/audience.rs"]
mod tests;
