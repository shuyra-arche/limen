//! Independently retained completion of one original local Mapping.

use limen_treaty::model::InternalRange;

use crate::{
    basis::cell::AccessId,
    metal::sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{Error, MappingId, Placement};

/// The original local translation ended and all accepted physical uses of
/// these revisions settled. The old native leaf claims are reusable; another
/// Mapping, Span or Cell may already own the corresponding positions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingRetired {
    pub mapping: MappingId,
    pub placement: Placement,
    pub range: InternalRange,
    pub observed_revision: u64,
    pub revision: u64,
    pub target_revision: Option<u64>,
    pub access: AccessId,
    pub target_access: Option<AccessId>,
}

#[derive(Clone, Copy)]
enum State {
    Empty,
    Pending { mapping: MappingId, revision: u64 },
    Done(MappingRetired),
}

/// One prepaid observation position. A registered observer retains only the
/// original identities and result; it does not hold the Mapping or its RAM.
pub struct MappingRetirement(TurnLock<State>);

impl MappingRetirement {
    pub const fn new() -> Self {
        Self(TurnLock::new(State::Empty))
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original retirement observer");
    }

    fn position<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut State {
        held.access(&self.0).expect("original retirement observer")
    }

    pub(super) fn attach(
        &self,
        held: &mut TurnAccess<'_>,
        mapping: MappingId,
        revision: u64,
    ) -> Result<(), Error> {
        let state = self.position(held);
        match *state {
            State::Empty => *state = State::Pending { mapping, revision },
            State::Pending {
                mapping: original,
                revision: original_revision,
            } if original == mapping && original_revision == revision => {}
            _ => return Err(Error::Busy),
        }
        Ok(())
    }

    pub(super) fn pending_revision(
        &self,
        held: &mut TurnAccess<'_>,
        id: MappingId,
    ) -> Result<u64, Error> {
        match *self.position(held) {
            State::Pending { mapping, revision } if mapping == id => Ok(revision),
            _ => Err(Error::State),
        }
    }

    pub(super) fn complete(&self, held: &mut TurnAccess<'_>, result: MappingRetired) {
        *self.position(held) = State::Done(result);
    }

    /// Read the original completion even after the Mapping, Nest or Cell
    /// slots have been reused. None means this exact Mapping is still pending.
    pub fn observe(&self, id: MappingId) -> Result<Option<MappingRetired>, Error> {
        self.0.acquire(|state| match *state {
            State::Pending { mapping, .. } if mapping == id => Ok(None),
            State::Done(result) if result.mapping == id => Ok(Some(result)),
            _ => Err(Error::Gone),
        })?
    }

    /// Recover capacity only for this exact completed observation.
    pub fn acknowledge(&self, result: MappingRetired) -> Result<(), Error> {
        self.0.acquire(|state| match *state {
            State::Done(original) if original == result => {
                *state = State::Empty;
                Ok(())
            }
            _ => Err(Error::Gone),
        })?
    }
}

impl Default for MappingRetirement {
    fn default() -> Self {
        Self::new()
    }
}
