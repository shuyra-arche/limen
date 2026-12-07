//! A source's prepaid links to decisions held by a wait set.

use core::{num::NonZeroU64, ptr};

use super::{Member, WaitError};
use crate::basis::pend::{RegisteredUse, Registration, UseTarget};

/// One incarnation of the source using this table. A Copy observation supply
/// can be attached to a different queue once every original link has settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SourceId {
    pub(crate) address: usize,
    pub(crate) generation: NonZeroU64,
}

/// Identifies a link in its original table, independent of the Tock it serves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RegistrationId {
    table: usize,
    source: SourceId,
    slot: usize,
    generation: NonZeroU64,
}

impl RegistrationId {
    pub(crate) fn target(self) -> UseTarget {
        UseTarget::new::<Self>(
            self.table,
            self.source.generation,
            self.slot,
            self.generation,
        )
    }
}

enum Slot {
    Free(Option<usize>),
    Reserved(Member),
    Linked(Member, Option<RegisteredUse>),
    Exhausted,
}

struct Record {
    generation: NonZeroU64,
    slot: Slot,
}

pub(crate) struct Registrations<const N: usize> {
    source: Option<SourceId>,
    records: [Record; N],
    unused: usize,
    free: Option<usize>,
    count: usize,
}

impl<const N: usize> Registrations<N> {
    pub(crate) const fn new() -> Self {
        Self {
            source: None,
            records: [const {
                Record {
                    generation: NonZeroU64::MIN,
                    slot: Slot::Free(None),
                }
            }; N],
            unused: 0,
            free: None,
            count: 0,
        }
    }

    pub(crate) fn has_waits(&self) -> bool {
        self.count != 0
    }

    pub(crate) fn reserve(
        &mut self,
        source: SourceId,
        member: Member,
    ) -> Result<RegistrationId, WaitError> {
        if self.source.is_some_and(|original| original != source) {
            return Err(WaitError::Gone);
        }
        let slot = match self.free {
            Some(slot) => {
                let Slot::Free(next) = self.records[slot].slot else {
                    unreachable!("free registration");
                };
                self.free = next;
                slot
            }
            None if self.unused < N => {
                self.unused += 1;
                self.unused - 1
            }
            None if N != 0 && self.count == 0 => return Err(WaitError::IdentityExhausted),
            None => return Err(WaitError::Capacity),
        };
        self.source = Some(source);
        self.count += 1;
        self.records[slot].slot = Slot::Reserved(member);
        Ok(RegistrationId {
            table: ptr::from_ref(self).addr(),
            source,
            slot,
            generation: self.records[slot].generation,
        })
    }

    pub(crate) fn linked_grant(
        &self,
        local: RegistrationId,
        member: Member,
    ) -> Result<Option<Registration>, WaitError> {
        let record = self.original(local)?;
        match &record.slot {
            Slot::Linked(original, grant) if *original == member => {
                let locator = grant.as_ref().map(RegisteredUse::locator);
                if locator.is_some_and(|grant| grant.target() != self.use_target(local)) {
                    return Err(WaitError::Gone);
                }
                Ok(locator)
            }
            _ => Err(WaitError::Gone),
        }
    }

    fn original(&self, local: RegistrationId) -> Result<&Record, WaitError> {
        let record = self.records.get(local.slot).ok_or(WaitError::Gone)?;
        if local.table != ptr::from_ref(self).addr()
            || self.source != Some(local.source)
            || local.generation != record.generation
        {
            return Err(WaitError::Gone);
        }
        Ok(record)
    }

    fn check_reserved(&self, local: RegistrationId, member: Member) {
        assert!(
            matches!(self.original(local), Ok(Record { slot: Slot::Reserved(original), .. }) if *original == member)
        );
    }

    pub(crate) fn use_target(&self, local: RegistrationId) -> UseTarget {
        self.original(local).expect("original registration");
        local.target()
    }

    pub(crate) fn publish(
        &mut self,
        local: RegistrationId,
        member: Member,
        grant: Option<RegisteredUse>,
    ) {
        self.check_reserved(local, member);
        assert!(
            grant
                .as_ref()
                .is_none_or(|grant| grant.locator().target() == self.use_target(local)),
            "original registration use target"
        );
        self.records[local.slot].slot = Slot::Linked(member, grant);
    }

    pub(crate) fn rollback(&mut self, local: RegistrationId, member: Member) {
        self.check_reserved(local, member);
        self.recycle(local.slot);
    }

    pub(crate) fn retire(&mut self, local: RegistrationId, member: Member) {
        self.linked_grant(local, member)
            .expect("original published registration");
        self.recycle(local.slot);
    }

    fn recycle(&mut self, slot: usize) {
        let record = &mut self.records[slot];
        record.slot = match record.generation.checked_add(1) {
            Some(next) => {
                record.generation = next;
                Slot::Free(self.free.replace(slot))
            }
            None => Slot::Exhausted,
        };
        self.release_source();
    }

    fn release_source(&mut self) {
        self.count -= 1;
        if self.count == 0 {
            self.source = None;
        }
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
    fn publish(&mut self, local: RegistrationId, member: Member, grant: Option<RegisteredUse>);
    fn rollback(&mut self, local: RegistrationId, member: Member);
    fn retire(&mut self, local: RegistrationId, member: Member);
}

impl<const N: usize> LocalTable for Registrations<N> {
    fn use_target(&self, local: RegistrationId) -> UseTarget {
        self.use_target(local)
    }

    fn linked_grant(
        &self,
        local: RegistrationId,
        member: Member,
    ) -> Result<Option<Registration>, WaitError> {
        self.linked_grant(local, member)
    }

    fn publish(&mut self, local: RegistrationId, member: Member, grant: Option<RegisteredUse>) {
        self.publish(local, member, grant);
    }

    fn rollback(&mut self, local: RegistrationId, member: Member) {
        self.rollback(local, member);
    }

    fn retire(&mut self, local: RegistrationId, member: Member) {
        self.retire(local, member);
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/sign/registration.rs"]
mod tests;
