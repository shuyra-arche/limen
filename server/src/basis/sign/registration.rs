//! A source's prepaid links to decisions held by a wait set.

use crate::utils::identity::treaty::{InlineTable, Key};
use core::{num::NonZeroU64, ptr};

use super::{Member, WaitError};
use crate::basis::pend::{PreparedUse, RegisteredUse, Registration, UseTarget};
use crate::utils::sync::treaty::TurnAccess;

/// One incarnation of the source using this table. A Copy observation supply
/// can be attached to a different queue once every original link has settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SourceId {
    pub(crate) address: usize,
    pub(crate) generation: NonZeroU64,
}

/// Identifies a link in its original table, independent of the Tock it serves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RegistrationId(Key<(usize, SourceId), NonZeroU64>);

impl RegistrationId {
    /// The original protected preflight still carries the target. Check
    /// it before the Use index becomes its sole owner, then install the
    /// linear registration at this reserved position in the same Turn.
    pub(crate) fn publish<'a, 't>(
        self,
        held: &'a mut TurnAccess<'t>,
        member: Member,
        grant: Option<PreparedUse>,
        table: impl FnOnce(&'a mut TurnAccess<'t>) -> &'a mut dyn LocalTable,
    ) {
        let grant = grant.map(|grant| {
            assert_eq!(
                grant.target(),
                self.target(),
                "original registration use target"
            );
            grant.publish(held)
        });
        table(held).link(self, member, grant);
    }

    pub(crate) fn target(self) -> UseTarget {
        let (table, source) = self.0.scope();
        UseTarget::new::<Self>(table, source.generation, self.0.slot(), self.0.generation())
    }
}

/// A private arm and a linked wait without a Pend both lack a grant.
/// Only the former can roll back. The latter belongs to the Tock.
enum Link {
    Reserved(Member),
    Linked(Member, Option<RegisteredUse>),
}

pub(crate) struct Registrations<const N: usize> {
    source: Option<SourceId>,
    records: InlineTable<Link, N, NonZeroU64>,
}

impl<const N: usize> Registrations<N> {
    pub(crate) const fn new() -> Self {
        Self {
            source: None,
            records: InlineTable::inline(),
        }
    }

    pub(crate) fn has_waits(&self) -> bool {
        !self.records.is_empty()
    }

    pub(crate) fn reserve(
        &mut self,
        source: SourceId,
        member: Member,
    ) -> Result<RegistrationId, WaitError> {
        if self.source.is_some_and(|original| original != source) {
            return Err(WaitError::Gone);
        }
        let key = self.records.next_key().map_err(WaitError::from)?;
        self.records.publish_next(key, Link::Reserved(member));
        self.source = Some(source);
        Ok(RegistrationId(
            key.in_scope((ptr::from_ref(self).addr(), source)),
        ))
    }

    fn original(&self, local: RegistrationId) -> Result<&Link, WaitError> {
        let (table, source) = local.0.scope();
        if table != ptr::from_ref(self).addr() || self.source != Some(source) {
            return Err(WaitError::Gone);
        }
        self.records.get(local.0.local()).ok_or(WaitError::Gone)
    }

    fn check_reserved(&self, local: RegistrationId, member: Member) {
        assert!(
            matches!(self.original(local), Ok(Link::Reserved(original)) if *original == member)
        );
    }

    fn recycle(&mut self, local: RegistrationId) -> Link {
        let link = self
            .records
            .remove_settled(local.0.local())
            .expect("original registration");
        if !self.has_waits() {
            self.source = None;
        }
        link
    }
}

/// Capacity-independent access to a source's exact held registration table.
pub(crate) trait LocalTable {
    fn use_target(&self, local: RegistrationId) -> UseTarget;
    fn linked_grant(
        &self,
        local: RegistrationId,
        member: Member,
    ) -> Result<Option<Registration>, WaitError>;
    fn link(&mut self, local: RegistrationId, member: Member, grant: Option<RegisteredUse>);
    fn rollback(&mut self, local: RegistrationId, member: Member);
    fn retire(&mut self, local: RegistrationId, member: Member) -> Option<RegisteredUse>;
}

impl<const N: usize> LocalTable for Registrations<N> {
    fn linked_grant(
        &self,
        local: RegistrationId,
        member: Member,
    ) -> Result<Option<Registration>, WaitError> {
        let Link::Linked(original, grant) = self.original(local)? else {
            return Err(WaitError::Gone);
        };
        if *original != member {
            return Err(WaitError::Gone);
        }
        // Discovery can plan the branch from this key. The joint
        // admission or retirement must resolve it under branch protection.
        Ok(grant.as_ref().map(RegisteredUse::locator))
    }

    fn use_target(&self, local: RegistrationId) -> UseTarget {
        self.original(local).expect("original registration");
        local.target()
    }

    fn link(&mut self, local: RegistrationId, member: Member, grant: Option<RegisteredUse>) {
        self.check_reserved(local, member);
        *self
            .records
            .get_mut(local.0.local())
            .expect("original reservation") = Link::Linked(member, grant);
    }

    fn rollback(&mut self, local: RegistrationId, member: Member) {
        self.check_reserved(local, member);
        self.recycle(local);
    }

    fn retire(&mut self, local: RegistrationId, member: Member) -> Option<RegisteredUse> {
        self.linked_grant(local, member)
            .expect("original published registration");
        let Link::Linked(_, owner) = self.recycle(local) else {
            unreachable!()
        };
        owner
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/sign/registration.rs"]
mod tests;
