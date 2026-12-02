//! The access ceiling and audience selected by the original physical grant.
#[cfg(limen_cooperative)]
use super::super::Error;

#[cfg(limen_cooperative)]
use crate::basis::{
    nest::{AssociationId, ContextId, QualificationId, RequesterSlotId},
    unit::UnitId,
};

/// Physical byte access rights; the original issuer chooses the ceiling at Cell publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights(u8);

impl Rights {
    pub const READ: Self = Self(1);
    pub const WRITE: Self = Self(2);
    pub const EXECUTE: Self = Self(4);
    pub const READ_WRITE: Self = Self(3);
    pub const READ_EXECUTE: Self = Self(5);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn covers(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) struct ConsumerKey {
    contract: core::any::TypeId,
    position: usize,
}

#[cfg(limen_cooperative)]
impl ConsumerKey {
    pub(in crate::basis::cell) fn of<T: 'static>(position: &'static T) -> Self {
        Self {
            contract: core::any::TypeId::of::<T>(),
            position: core::ptr::from_ref(position).addr(),
        }
    }
}

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) enum Audience {
    Direct(ConsumerKey),
    Context(ContextAudience),
}

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) struct ContextAudience {
    pub(in crate::basis::cell) context: ContextId,
    qualification: QualificationId,
    pub(in crate::basis::cell) sources: SourceSelection,
    subjects: SubjectSelection,
}

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) enum SourceSelection {
    Open,
    Slot(RequesterSlotId),
    Association(AssociationId),
    Associations(&'static [AssociationId]),
}

#[cfg(limen_cooperative)]
impl SourceSelection {
    fn covers(self, child: Self) -> bool {
        use SourceSelection::*;
        match (self, child) {
            (Open, _) => true,
            (Slot(parent), Slot(child)) => parent == child,
            (Slot(parent), Association(child)) => parent == child.source,
            (Slot(parent), Associations(children)) => {
                children.iter().all(|child| parent == child.source)
            }
            (Association(parent), Association(child)) => parent == child,
            (Associations(parents), Association(child)) => parents.contains(&child),
            (Associations(parents), Associations(children)) => {
                children.iter().all(|child| parents.contains(child))
            }
            _ => false,
        }
    }
}

#[cfg(limen_cooperative)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis) enum SubjectSelection {
    Any,
    Admitted,
    Units(&'static [UnitId]),
}

#[cfg(limen_cooperative)]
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

#[cfg(limen_cooperative)]
impl Audience {
    fn selected(
        context: ContextId,
        qualification: QualificationId,
        sources: SourceSelection,
        subjects: SubjectSelection,
    ) -> Self {
        Self::Context(ContextAudience {
            context,
            qualification,
            sources,
            subjects,
        })
    }

    pub(in crate::basis) fn qualified_sources(context: ContextId, scope: QualificationId) -> Self {
        Self::selected(context, scope, SourceSelection::Open, SubjectSelection::Any)
    }

    pub(in crate::basis) fn selected_source(context: ContextId, source: RequesterSlotId) -> Self {
        Self::selected(
            context,
            source.qualification(),
            SourceSelection::Slot(source),
            SubjectSelection::Any,
        )
    }

    pub(in crate::basis) fn reserved_source(reservation: AssociationId) -> Self {
        Self::selected(
            reservation.context,
            reservation.source.qualification(),
            SourceSelection::Association(reservation),
            SubjectSelection::Any,
        )
    }

    pub(in crate::basis) fn units(
        context: ContextId,
        qualification: QualificationId,
        subjects: SubjectSelection,
    ) -> Self {
        Self::selected(context, qualification, SourceSelection::Open, subjects)
    }

    pub(in crate::basis) fn selected_units(
        self,
        context: ContextId,
        qualification: QualificationId,
    ) -> Option<&'static [UnitId]> {
        match self {
            Self::Context(ContextAudience {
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
        context: ContextId,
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

    pub(in crate::basis::cell) fn matches_scope(
        self,
        context: ContextId,
        qualification: QualificationId,
    ) -> bool {
        matches!(
            self,
            Self::Context(audience)
                if audience.context == context && audience.qualification == qualification
        )
    }

    pub(in crate::basis::cell) fn covers(self, child: Self) -> bool {
        match (self, child) {
            (Self::Direct(parent), Self::Direct(child)) => parent == child,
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
pub struct AccessRequest {
    pub(in crate::basis::cell) rights: Rights,
    #[cfg(limen_cooperative)]
    pub(in crate::basis::cell) audience: Option<Audience>,
}

impl From<Rights> for AccessRequest {
    /// A byte access without any projection audience.
    fn from(rights: Rights) -> Self {
        Self {
            rights,
            #[cfg(limen_cooperative)]
            audience: None,
        }
    }
}

#[cfg(limen_cooperative)]
impl AccessRequest {
    /// Authorize the one separately qualified isolation group in this exact
    /// device Context. The resulting access cannot be consumed by a CPU.
    pub fn for_requester(context: ContextId, source: RequesterSlotId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::selected_source(context, source)),
        }
    }

    /// Permit future sources only after the device owner qualifies their entire
    /// isolation group for the original Context's supported singleton profile.
    pub fn for_qualified_requesters(
        context: ContextId,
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
        context: ContextId,
        qualification: QualificationId,
        members: &'static [UnitId],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.len() > Self::MAX_RESERVATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::units(
                context,
                qualification,
                SubjectSelection::Units(members),
            )),
        })
    }

    pub const MAX_RESERVATIONS: usize = 8;

    /// The immutable caller-paid list names exact, previously reserved associations.
    pub fn for_reservations(
        context: ContextId,
        qualification: QualificationId,
        members: &'static [AssociationId],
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
                SourceSelection::Associations(members),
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

    pub fn for_admitted(
        context: ContextId,
        qualification: QualificationId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::units(
                context,
                qualification,
                SubjectSelection::Admitted,
            )),
        }
    }
}

#[cfg(limen_cooperative)]
impl AccessRequest {
    pub(crate) fn for_direct<T: 'static>(owner: &'static T, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::Direct(ConsumerKey::of(owner))),
        }
    }
}
