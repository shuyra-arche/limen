//! Prepaid completion positions for original address relations and projections.

use limen_treaty::model::NestRange;

use crate::{
    basis::cell::AccessId,
    metal::sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{Error, MappingId, Placement, ProjectionId};

/// All projections of this original address relation have settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MappingRetired {
    pub mapping: MappingId,
    pub placement: Placement,
    pub range: NestRange,
}

/// Native effects and original/target Cell accesses of this projection settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectionRetired {
    pub projection: ProjectionId,
    pub observed_revision: u64,
    pub revision: u64,
    pub target_revision: Option<u64>,
    pub access: AccessId,
    pub target_access: Option<AccessId>,
}

pub type MappingRetirement = Retirement<MappingId, (), MappingRetired>;
pub type ProjectionRetirement = Retirement<ProjectionId, u64, ProjectionRetired>;

#[cfg(feature = "verification")]
#[path = "../../../tests/basis/nest/retirement.rs"]
mod verification;

/// Original one-shot Protect decision, including its intended revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtectId {
    pub projection: ProjectionId,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtectOutcome {
    Applied(ProtectId),
    Withdrawn(ProtectId),
}

pub type ProtectCompletion = Retirement<ProtectId, (), ProtectOutcome>;

#[derive(Clone, Copy)]
enum State<I, V, R> {
    Empty,
    Pending(I, V),
    Done(I, R),
}

/// A single externally owned result position, reserved before closure.
/// The caller can retain a result across reuse of the original object slot.
pub struct Retirement<I, V, R>(TurnLock<State<I, V, R>>);

impl<I: Copy + Eq, V: Copy + Eq, R: Copy + Eq> Retirement<I, V, R> {
    pub const fn new() -> Self {
        Self(TurnLock::new(State::Empty))
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original retirement observer");
    }

    fn position<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut State<I, V, R> {
        held.access(&self.0).expect("original retirement observer")
    }

    pub(super) fn require_empty(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if matches!(self.position(held), State::Empty) {
            Ok(())
        } else {
            Err(Error::Busy)
        }
    }

    pub(super) fn attach(&self, held: &mut TurnAccess<'_>, id: I, version: V) -> Result<(), Error> {
        let state = self.position(held);
        match *state {
            State::Empty => *state = State::Pending(id, version),
            State::Pending(original, observed) if original == id && observed == version => {}
            _ => return Err(Error::Busy),
        }
        Ok(())
    }

    pub(super) fn pending(&self, held: &mut TurnAccess<'_>, id: I) -> Result<V, Error> {
        match *self.position(held) {
            State::Pending(original, version) if original == id => Ok(version),
            _ => Err(Error::State),
        }
    }

    pub(super) fn complete(&self, held: &mut TurnAccess<'_>, id: I, result: R) {
        *self.position(held) = State::Done(id, result);
    }

    pub fn observe(&self, id: I) -> Result<Option<R>, Error> {
        self.0.acquire(|state| match *state {
            State::Pending(original, _) if original == id => Ok(None),
            State::Done(original, result) if original == id => Ok(Some(result)),
            _ => Err(Error::Gone),
        })?
    }

    pub fn acknowledge(&self, result: R) -> Result<(), Error> {
        self.0.acquire(|state| match *state {
            State::Done(_, original) if original == result => {
                *state = State::Empty;
                Ok(())
            }
            _ => Err(Error::Gone),
        })?
    }
}

impl<I: Copy + Eq, V: Copy + Eq, R: Copy + Eq> Default for Retirement<I, V, R> {
    fn default() -> Self {
        Self::new()
    }
}

impl super::State {
    /// One bounded logical cleanup step. Each real native owner advances its
    /// own effects independently after this shared address closure.
    pub(crate) fn retirement_work(
        &mut self,
        nest: super::NestId,
    ) -> Result<(Option<MappingId>, Option<(super::SpanId, super::SpanPhase)>), Error> {
        let record = self.record(nest)?;
        if record.phase != super::Phase::Draining || record.recoverable_refs != 0 {
            return Err(Error::Busy);
        }
        let mapping = self.address.mappings.next_retirement();
        if let Some(id) = mapping {
            self.address.mappings.close(id)?;
        }
        let span = self.address.spans.next_retirement().and_then(|(id, phase, range)| {
            (phase == super::SpanPhase::Open || !self.address.mappings.overlaps(range))
                .then_some((id, phase))
        });
        self.drain_rootless_context(nest)?;
        Ok((mapping, span))
    }

    pub(crate) fn check_span_release(&mut self, id: super::SpanId) -> Result<(), Error> {
        let span = self.address.spans.observe(id)?;
        if span.phase != super::SpanPhase::Shutting {
            return Err(Error::State);
        }
        if self.address.mappings.overlaps(span.range) {
            return Err(Error::Busy);
        }
        Ok(())
    }
}
