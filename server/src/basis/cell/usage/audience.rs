//! The access ceiling and audience selected by the original physical grant.
use super::super::{CareId, Error, Rights, care::usage::ReceiverId};

use crate::basis::{
    nest::{DeckId, LinkId, PierId, QualificationId},
    unit::UnitId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConsumerKey {
    contract: core::any::TypeId,
    position: usize,
}

impl ConsumerKey {
    pub(in crate::basis::cell) fn of<T: 'static>(position: &'static T) -> Self {
        Self {
            contract: core::any::TypeId::of::<T>(),
            position: core::ptr::from_ref(position).addr(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Audience {
    Direct(ConsumerKey),
    Deck(DeckAudience),
    Care { round: CareId, receiver: ReceiverId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DeckAudience {
    pub(in crate::basis::cell) deck: DeckId,
    qualification: QualificationId,
    pub(super) sources: SourceSelection,
    subjects: SubjectSelection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SourceSelection {
    Open,
    Pier(PierId),
    Link(LinkId),
    Links(&'static [LinkId]),
}

impl SourceSelection {
    fn covers(self, child: Self) -> bool {
        use SourceSelection::*;
        match (self, child) {
            (Open, _) => true,
            (Pier(parent), Pier(child)) => parent == child,
            (Pier(parent), Link(child)) => parent == child.source,
            (Pier(parent), Links(children)) => children.iter().all(|child| parent == child.source),
            (Link(parent), Link(child)) => parent == child,
            (Links(parents), Link(child)) => parents.contains(&child),
            (Links(parents), Links(children)) => {
                children.iter().all(|child| parents.contains(child))
            }
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SubjectSelection {
    Any,
    Admitted,
    Units(&'static [UnitId]),
}

impl SubjectSelection {
    fn covers(self, child: Self) -> bool {
        use SubjectSelection::*;
        match (self, child) {
            (Any, _) | (Admitted, Admitted | Units(_)) => true,
            (Units(allowed), Units(selected)) => selected.iter().all(|id| allowed.contains(id)),
            _ => false,
        }
    }
}

impl Audience {
    pub(in crate::basis::cell) fn pier(
        &self,
        deck: crate::basis::nest::identity::DeckId,
    ) -> Option<crate::basis::nest::identity::PierId> {
        match self {
            Audience::Deck(audience) if audience.deck == deck => match audience.sources {
                SourceSelection::Link(id) => Some(id.source),
                SourceSelection::Pier(source) => Some(source),
                _ => None,
            },
            _ => None,
        }
    }

    fn selected(
        deck: DeckId,
        qualification: QualificationId,
        sources: SourceSelection,
        subjects: SubjectSelection,
    ) -> Self {
        Self::Deck(DeckAudience {
            deck,
            qualification,
            sources,
            subjects,
        })
    }

    pub(in crate::basis) fn qualified_sources(deck: DeckId, scope: QualificationId) -> Self {
        Self::selected(deck, scope, SourceSelection::Open, SubjectSelection::Any)
    }

    pub(in crate::basis) fn selected_source(deck: DeckId, source: PierId) -> Self {
        Self::selected(
            deck,
            source.qualification(),
            SourceSelection::Pier(source),
            SubjectSelection::Any,
        )
    }

    pub(in crate::basis) fn reserved_source(reservation: LinkId) -> Self {
        Self::selected(
            reservation.deck,
            reservation.source.qualification(),
            SourceSelection::Link(reservation),
            SubjectSelection::Any,
        )
    }

    pub(in crate::basis) fn units(
        deck: DeckId,
        qualification: QualificationId,
        members: &'static [UnitId],
    ) -> Result<Self, Error> {
        if members.len() > UseRequest::MAX_RESERVATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self::selected(
            deck,
            qualification,
            SourceSelection::Open,
            SubjectSelection::Units(members),
        ))
    }

    pub(in crate::basis) fn admitted(deck: DeckId, qualification: QualificationId) -> Self {
        Self::selected(
            deck,
            qualification,
            SourceSelection::Open,
            SubjectSelection::Admitted,
        )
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
                subjects: SubjectSelection::Units(units),
                ..
            }) if original == deck && scope == qualification => Some(units),
            _ => None,
        }
    }

    pub(in crate::basis::cell) fn allows_unit(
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
            && audience.sources == SourceSelection::Open
            && match audience.subjects {
                SubjectSelection::Any | SubjectSelection::Admitted => true,
                SubjectSelection::Units(members) => members.contains(&unit),
            }
    }

    pub(crate) fn matches_scope(self, deck: DeckId, qualification: QualificationId) -> bool {
        matches!(
            self,
            Self::Deck(audience)
                if audience.deck == deck && audience.qualification == qualification
        )
    }

    pub(in crate::basis) fn covers(self, child: Self) -> bool {
        match (self, child) {
            (Self::Direct(parent), Self::Direct(child)) => parent == child,
            (Self::Care { .. }, Self::Care { .. }) => self == child,
            (Self::Deck(parent), Self::Deck(child)) => {
                parent.deck == child.deck
                    && parent.qualification == child.qualification
                    && parent.sources.covers(child.sources)
                    && parent.subjects.covers(child.subjects)
            }
            _ => false,
        }
    }
}

/// Scope selected by the original physical access issuer. An explicit
/// projection request permits the eligible members of one exact Deck
/// to use these bytes under the supplied rights.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UseRequest {
    pub(in crate::basis::cell) rights: Rights,
    pub(in crate::basis::cell) audience: Option<Audience>,
}

impl From<Rights> for UseRequest {
    /// A byte access without any projection audience.
    fn from(rights: Rights) -> Self {
        Self {
            rights,
            audience: None,
        }
    }
}

impl UseRequest {
    /// Authorize one separately qualified source in this exact Deck.
    /// The resulting access remains restricted to that source position.
    pub fn for_requester(deck: DeckId, source: PierId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::selected_source(deck, source)),
        }
    }

    /// Permit present and future sources within the original Deck and
    /// qualification scope. Each source must still pass its actual admission.
    pub fn for_qualified_requesters(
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
                SourceSelection::Links(members),
                SubjectSelection::Any,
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

impl UseRequest {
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
