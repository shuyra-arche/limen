//! The access ceiling and audience selected by the original physical grant.
#[cfg(limen_cooperative)]
use super::super::Error;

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
    Cpu(crate::basis::nest::identity::ContextId),
    Units(
        crate::basis::nest::identity::ContextId,
        &'static [crate::basis::unit::UnitId],
    ),
    Requester(
        crate::basis::nest::identity::ContextId,
        crate::basis::nest::identity::RequesterSlotId,
    ),
    Reserved(crate::basis::nest::identity::RequesterReservation),
    Closed(
        crate::basis::nest::identity::ContextId,
        &'static [crate::basis::nest::identity::RequesterReservation],
    ),
    Qualified(crate::basis::nest::identity::ContextId),
}

#[cfg(limen_cooperative)]
impl Audience {
    pub(in crate::basis::cell) fn covers(self, child: Self) -> bool {
        use Audience::*;
        match (self, child) {
            (Cpu(parent), Units(context, _)) => parent == context,
            (Units(parent, allowed), Units(context, selected)) => {
                parent == context && selected.iter().all(|id| allowed.contains(id))
            }
            (Qualified(parent), Qualified(id) | Requester(id, _) | Closed(id, _)) => parent == id,
            (Qualified(parent), Reserved(id)) => parent == id.context,
            (Requester(parent, source), Reserved(id)) => {
                parent == id.context && source == id.source
            }
            (Closed(parent, members), Reserved(id)) => {
                parent == id.context && members.contains(&id)
            }
            (Closed(parent, allowed), Closed(id, selected)) => {
                parent == id && selected.iter().all(|member| allowed.contains(member))
            }
            (Requester(parent, source), Closed(id, selected)) => {
                parent == id && selected.iter().all(|member| member.source == source)
            }
            _ => self == child,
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
    pub fn for_requester(
        context: crate::basis::nest::identity::ContextId,
        source: crate::basis::nest::identity::RequesterSlotId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::Requester(context, source)),
        }
    }

    /// Permit future sources only after the device owner qualifies their entire
    /// isolation group for the original Context's supported singleton profile.
    pub fn for_qualified_requesters(
        context: crate::basis::nest::identity::ContextId,
        rights: Rights,
    ) -> Self {
        Self {
            rights,
            audience: Some(Audience::Qualified(context)),
        }
    }

    /// Authorize exactly these Unit generations, including an empty population.
    pub fn for_units(
        context: crate::basis::nest::identity::ContextId,
        members: &'static [crate::basis::unit::UnitId],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.len() > Self::MAX_RESERVATIONS {
            return Err(Error::Capacity);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::Units(context, members)),
        })
    }

    pub const MAX_RESERVATIONS: usize = 8;

    /// The immutable caller-paid list names exact, previously reserved associations.
    pub fn for_reservations(
        context: crate::basis::nest::identity::ContextId,
        members: &'static [crate::basis::nest::identity::RequesterReservation],
        rights: Rights,
    ) -> Result<Self, Error> {
        if members.is_empty()
            || members.len() > Self::MAX_RESERVATIONS
            || members.iter().any(|m| m.context != context)
        {
            return Err(Error::Scope);
        }
        Ok(Self {
            rights,
            audience: Some(Audience::Closed(context, members)),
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

    pub fn for_context(context: crate::basis::nest::identity::ContextId, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::Cpu(context)),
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
