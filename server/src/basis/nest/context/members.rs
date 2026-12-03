//! Prepaid discovery of the exact Unit generations admitted to one Context.

use super::{ContextId, Nest};
use crate::{
    basis::{nest::Error, unit::UnitId},
    metal::identity::treaty::{Entry, GenerationTable, Key, Reservation, ReserveError},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Member {
    context: ContextId,
    unit: UnitId,
}

/// One record per simultaneous Unit association. Records are retired by the
/// original Unit publication rollback or Ended commit.
pub struct MemberStorage<const N: usize>([Entry<Member>; N]);

impl<const N: usize> MemberStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}

impl<const N: usize> Default for MemberStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct Members {
    records: GenerationTable<'static, usize, Member>,
}

impl Members {
    pub(crate) fn reserve(&mut self) -> Result<Reservation<usize>, Error> {
        self.records.reserve().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })
    }

    pub(crate) fn publish(
        &mut self,
        reservation: Reservation<usize>,
        context: ContextId,
        unit: UnitId,
    ) -> Key<usize> {
        let key = reservation.key();
        self.records
            .publish(reservation, Member { context, unit })
            .expect("original reserved member");
        key
    }

    pub(crate) fn cancel(&mut self, reservation: Reservation<usize>) {
        let returned = self
            .records
            .cancel(reservation)
            .expect("original private member");
        self.records.release(returned).expect("cancelled member");
    }

    pub(crate) fn remove(
        &mut self,
        key: Key<usize>,
        context: ContextId,
        unit: UnitId,
    ) -> Result<(), Error> {
        if self.records.get(key) != Some(&Member { context, unit }) {
            return Err(Error::Gone);
        }
        self.records.detach(key).expect("original member");
        let (done, _) = self.records.reclaim(key).expect("detached member");
        self.records.release(done).expect("completed member");
        Ok(())
    }
}

impl Nest {
    /// Supply a membership directory before the Nest is first published.
    /// Ordinary trusted Nest construction can still use the counted profile.
    pub fn track_members<const N: usize>(
        &mut self,
        storage: &'static mut MemberStorage<N>,
    ) -> Result<(), Error> {
        if N == 0 {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        let state = self.state.get_mut();
        if state.generation.is_some() || state.members.is_some() {
            return Err(Error::State);
        }
        state.members = Some(Members {
            records: GenerationTable::new(scope, &mut storage.0).map_err(|_| Error::Capacity)?,
        });
        Ok(())
    }
}

impl super::super::State {
    /// Snapshot the original retained Unit generations when a directory is
    /// supplied. The counted profile is only usable with an open subject
    /// selection; source_audience still rejects an unprovable closed selection.
    pub(crate) fn shared_members<const N: usize>(
        &mut self,
        context: ContextId,
    ) -> Result<(usize, Option<[Option<UnitId>; N]>), Error> {
        let count = self.context_record(context)?.units;
        let Some(members) = self.members.as_ref() else {
            return Ok((count, None));
        };
        if members.records.capacity() > N || count > N {
            return Err(Error::Capacity);
        }
        let mut snapshot = [None; N];
        let mut retained = 0;
        for position in 0..members.records.capacity() {
            if let Some((_, member)) = members.records.published_at(position)
                && member.context == context
            {
                snapshot[position] = Some(member.unit);
                retained += 1;
            }
        }
        if retained != count {
            return Err(Error::Busy);
        }
        Ok((count, Some(snapshot)))
    }

    /// All Units, including Ending and in-flight associations, remain in the
    /// paid member directory until the original joint Ended commit.
    pub(crate) fn source_audience(
        &mut self,
        id: ContextId,
        qualification: &'static crate::basis::nest::Qualification,
        audience: Option<crate::basis::cell::Audience>,
    ) -> Result<crate::basis::cell::Audience, Error> {
        use crate::basis::cell::{AccessRequest, Audience, SubjectSelection};
        self.context_record(id)?;
        let qualification = qualification.id();
        let Some(allowed) =
            audience.and_then(|audience| audience.selected_units(id, qualification))
        else {
            return Ok(Audience::units(
                id,
                qualification,
                SubjectSelection::Admitted,
            ));
        };
        let count = self.context_record(id)?.units;
        if count != 0 {
            let members = self.members.as_ref().ok_or(Error::Scope)?;
            if members.records.capacity() > AccessRequest::MAX_RESERVATIONS {
                return Err(Error::Capacity);
            }
            let mut admitted = 0;
            for slot in 0..members.records.capacity() {
                if let Some((_, m)) = members.records.published_at(slot)
                    && m.context == id
                {
                    if !allowed.contains(&m.unit) {
                        return Err(Error::Cell(crate::basis::cell::Error::Scope));
                    }
                    admitted += 1;
                }
            }
            if admitted != count {
                return Err(Error::Scope);
            }
        }
        Ok(Audience::units(
            id,
            qualification,
            SubjectSelection::Units(allowed),
        ))
    }
}

impl Nest {
    /// Inspect one prepaid association of the requested Context generation.
    pub fn context_member_at(
        &self,
        context: ContextId,
        slot: usize,
    ) -> Result<Option<UnitId>, Error> {
        self.state.acquire(|state| {
            state.record(context.nest())?;
            state.context_record(context)?;
            let members = state.members.as_ref().ok_or(Error::Scope)?;
            if slot >= members.records.capacity() {
                return Err(Error::Scope);
            }
            Ok(members
                .records
                .published_at(slot)
                .and_then(|(_, member)| (member.context == context).then_some(member.unit)))
        })?
    }
}
