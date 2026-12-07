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
    Context(DeckAudience),
    Maintenance { round: CareId, receiver: ReceiverId },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DeckAudience {
    pub(in crate::basis::cell) context: DeckId,
    qualification: QualificationId,
    pub(super) sources: SourceSelection,
    subjects: SubjectSelection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SourceSelection {
    Open,
    Slot(PierId),
    Association(LinkId),
    Links(&'static [LinkId]),
}

impl SourceSelection {
    fn covers(self, child: Self) -> bool {
        use SourceSelection::*;
        match (self, child) {
            (Open, _) => true,
            (Slot(parent), Slot(child)) => parent == child,
            (Slot(parent), Association(child)) => parent == child.source,
            (Slot(parent), Links(children)) => children.iter().all(|child| parent == child.source),
            (Association(parent), Association(child)) => parent == child,
            (Links(parents), Association(child)) => parents.contains(&child),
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
    pub(in crate::basis::cell) fn requester(
        &self,
        context: crate::basis::nest::identity::DeckId,
    ) -> Option<crate::basis::nest::identity::PierId> {
        match self {
            Audience::Context(audience) if audience.context == context => match audience.sources {
                SourceSelection::Association(id) => Some(id.source),
                SourceSelection::Slot(source) => Some(source),
                _ => None,
            },
            _ => None,
        }
    }

    fn selected(
        context: DeckId,
        qualification: QualificationId,
        sources: SourceSelection,
        subjects: SubjectSelection,
    ) -> Self {
        Self::Context(DeckAudience {
            context,
            qualification,
            sources,
            subjects,
        })
    }

    pub(in crate::basis) fn qualified_sources(context: DeckId, scope: QualificationId) -> Self {
        Self::selected(context, scope, SourceSelection::Open, SubjectSelection::Any)
    }

    pub(in crate::basis) fn selected_source(context: DeckId, source: PierId) -> Self {
        Self::selected(
            context,
            source.qualification(),
            SourceSelection::Slot(source),
            SubjectSelection::Any,
        )
    }

    pub(in crate::basis) fn reserved_source(reservation: LinkId) -> Self {
        Self::selected(
            reservation.context,
            reservation.source.qualification(),
            SourceSelection::Association(reservation),
            SubjectSelection::Any,
        )
    }

    pub(in crate::basis) fn units(
        context: DeckId,
        qualification: QualificationId,
        members: &'static [UnitId],
    ) -> Result<Self, Error> {
        if members.len() > UseRequest::MAX_RESERVATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self::selected(
            context,
            qualification,
            SourceSelection::Open,
            SubjectSelection::Units(members),
        ))
    }

    pub(in crate::basis) fn admitted(context: DeckId, qualification: QualificationId) -> Self {
        Self::selected(
            context,
            qualification,
            SourceSelection::Open,
            SubjectSelection::Admitted,
        )
    }

    pub(in crate::basis) fn selected_units(
        self,
        context: DeckId,
        qualification: QualificationId,
    ) -> Option<&'static [UnitId]> {
        match self {
            Self::Context(DeckAudience {
                context: original,
                qualification: scope,
                subjects: SubjectSelection::Units(units),
                ..
            }) if original == context && scope == qualification => Some(units),
            _ => None,
        }
    }

    pub(in crate::basis::cell) fn allows_unit(
        self,
        context: DeckId,
        qualification: QualificationId,
        unit: UnitId,
    ) -> bool {
        let Self::Context(audience) = self else {
            return false;
        };
        audience.context == context
            && audience.qualification == qualification
            && audience.sources == SourceSelection::Open
            && match audience.subjects {
                SubjectSelection::Any | SubjectSelection::Admitted => true,
                SubjectSelection::Units(members) => members.contains(&unit),
            }
    }

    pub(crate) fn matches_scope(self, context: DeckId, qualification: QualificationId) -> bool {
        matches!(
            self,
            Self::Context(audience)
                if audience.context == context && audience.qualification == qualification
        )
    }

    pub(in crate::basis) fn covers(self, child: Self) -> bool {
        match (self, child) {
            (Self::Direct(parent), Self::Direct(child)) => parent == child,
            (Self::Maintenance { .. }, Self::Maintenance { .. }) => self == child,
            (Self::Context(parent), Self::Context(child)) => {
                parent.context == child.context
                    && parent.qualification == child.qualification
                    && parent.sources.covers(child.sources)
                    && parent.subjects.covers(child.subjects)
            }
            _ => false,
        }
    }
}

/// Scope selected by the original physical access issuer. An explicit
/// projection request permits the eligible members of one exact Context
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
    /// Authorize one separately qualified source in this exact Context.
    /// The resulting access remains restricted to that source position.
    pub fn for_requester(context: DeckId, source: PierId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::selected_source(context, source)),
        }
    }

    /// Permit present and future sources within the original Context and
    /// qualification scope. Each source must still pass its actual admission.
    pub fn for_qualified_requesters(
        context: DeckId,
        qualification: QualificationId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::qualified_sources(context, qualification)),
        }
    }

    /// Authorize exactly these Unit generations, including an empty population.
    pub fn for_units(
        context: DeckId,
        qualification: QualificationId,
        members: &'static [UnitId],
        rights: Rights,
    ) -> Result<Self, Error> {
        Ok(Self {
            rights,
            audience: Some(Audience::units(context, qualification, members)?),
        })
    }

    pub const MAX_RESERVATIONS: usize = 8;

    /// The immutable caller-paid list names exact, previously reserved associations.
    pub fn for_reservations(
        context: DeckId,
        qualification: QualificationId,
        members: &'static [LinkId],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.is_empty()
            || members.len() > Self::MAX_RESERVATIONS
            || members
                .iter()
                .any(|m| m.context != context || m.source.qualification() != qualification)
        {
            return Err(Error::Scope);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::selected(
                context,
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

    pub fn for_admitted(context: DeckId, qualification: QualificationId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::admitted(context, qualification)),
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
            audience: Some(Audience::Maintenance { round, receiver }),
        }
    }

    pub(crate) fn for_direct<T: 'static>(owner: &'static T, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::Direct(ConsumerKey::of(owner))),
        }
    }
}
