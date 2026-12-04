//! Publication of an Internal address domain before native installation.
use super::*;
use crate::basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess};
use core::ptr;

/// Initial authority to create logical Contexts, attach the installed profile
/// and close this exact Nest. Its stable storage pays for closure at publication.
#[derive(Clone, Copy)]
pub struct NestManagement(NestId);

impl NestManagement {
    pub(crate) fn id(self) -> NestId {
        self.0
    }
    pub(crate) fn owns(self, nest: NestId) -> bool {
        self.0 == nest
    }
}

/// A stable, prepaid successor position. Publication installs the original
/// close duty here before any ordinary rights can be exercised.
pub struct NestClose(TurnLock<Option<NestId>>);

impl NestClose {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn original(&self) -> Result<Option<NestId>, Error> {
        Ok(self.0.acquire(|original| *original)?)
    }

    fn with_original<R>(
        &self,
        nest: &Nest,
        id: NestId,
        mode: TurnMode,
        action: impl FnOnce(&mut Option<NestId>, &mut State) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut space = TurnWorkspace::<2>::new();
        let mut plan = space.plan();
        plan.insert(&self.0).expect("original close duty");
        plan.insert(&nest.state).expect("original Nest");
        plan.acquire(mode, |held| {
            if id.scope != ptr::from_ref(nest).addr() {
                return Err(Error::Scope);
            }
            let (original, state) = held
                .access_pair(&self.0, &nest.state)
                .expect("paid close duty and Nest");
            if *original != Some(id) {
                return Err(Error::Gone);
            }
            action(original, state)
        })?
    }

    pub fn shut(&self, nest: &Nest, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |_, state| state.shut_nest(id))
    }

    /// Only retirement of the original generation frees this position.
    pub fn acknowledge(&self, nest: &Nest, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |original, state| {
            if state.record(id).is_ok() {
                return Err(Error::Busy);
            }
            *original = None;
            Ok(())
        })
    }
}

impl Default for NestClose {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub(crate) fn shut_nest(&mut self, id: NestId) -> Result<(), Error> {
        let record = self.record(id)?;
        if record.phase == Phase::Open {
            record.phase = Phase::Shutting;
        }
        Ok(())
    }

    pub(crate) fn next_nest(&self, nest: &Nest) -> Result<NestId, Error> {
        if self.record.is_some()
            || !self.contexts.is_empty()
            || !self.address.spans.is_empty()
            || !self.address.mappings.is_empty()
        {
            return Err(Error::Busy);
        }
        Ok(NestId {
            scope: ptr::from_ref(nest).addr(),
            generation: Generation::next(self.generation).ok_or(Error::Exhausted)?,
        })
    }

    pub(crate) fn publish_nest(&mut self, id: NestId, domain: Option<NestRange>) {
        self.generation = Some(id.generation);
        self.record = Some(Record {
            id,
            domain,
            phase: Phase::Open,
            recoverable_refs: 0,
        });
    }
}

impl Nest {
    /// Publish a page-aligned Internal domain and its first grant in one Turn.
    pub fn publish_empty(
        &'static self,
        domain: NestRange,
        receiver: &'static DirectSlot<NestManagement>,
        close: &'static NestClose,
        mode: TurnMode,
    ) -> Result<(NestId, HoldingAccess<NestManagement>, BranchRevoker), Error> {
        let mut space = TurnWorkspace::<4>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        receiver.plan_publication(&mut plan);
        plan.insert(&close.0).expect("original close position");
        plan.acquire(mode, |held| {
            if held
                .access(&close.0)
                .expect("prepaid close position")
                .is_some()
            {
                return Err(Error::Busy);
            }
            let id = held
                .access(&self.state)
                .expect("original Nest")
                .next_nest(self)?;
            let (grant, revoker) = receiver
                .publish(held, NestManagement(id))
                .map_err(Error::Pend)?;
            held.access(&self.state)
                .expect("original Nest")
                .publish_nest(id, Some(domain));
            *held.access(&close.0).expect("preflighted close position") = Some(id);
            Ok((id, grant, revoker))
        })?
    }

    /// Publish a logical Context with its first grant and independent close position.
    pub fn create_empty_context(
        &self,
        management: HoldingAccess<NestManagement>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        let mut space = TurnWorkspace::<{ 4 + HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        management.plan(&mut plan).map_err(Error::Pend)?;
        initial.plan(&mut plan);
        plan.acquire(mode, |held| {
            let nest = management.resolve(held).map_err(Error::Pend)?.0;
            let id = held
                .access(&self.state)
                .expect("original Nest")
                .prepare_context(nest)?;
            let (grant, revoker) = initial.publish(held, ContextPermit::empty_management(id))?;
            held.access(&self.state)
                .expect("original Nest")
                .contexts
                .publish_empty(id);
            Ok((id, grant, revoker))
        })?
    }

    /// After the exact Context closes, any successor can return its logical slot.
    pub fn retire_empty_context(&self, id: ContextId) -> Result<(), Error> {
        self.state
            .acquire(|state| state.settle_rootless_context(id))?
    }

    pub fn shut_empty(
        &self,
        management: HoldingAccess<NestManagement>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        management.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let id = management.resolve(held).map_err(Error::Pend)?.0;
            held.access(&self.state)
                .expect("original Nest")
                .shut_nest(id)
        })?
    }

    /// Inspect a bounded set of logical obligations. Native owners advance separately.
    pub fn advance_retirement(&self, id: NestId) -> Result<Progress, Error> {
        self.state.acquire(|state| {
            let record = state.record(id)?;
            if record.phase == Phase::Open {
                return Err(Error::State);
            }
            if record.recoverable_refs != 0 {
                return Ok(Progress::Pending);
            }
            record.phase = Phase::Draining;
            if state.drain_rootless_context(id)? {
                return Ok(Progress::Pending);
            }
            if !state.address.spans.is_empty() || !state.address.mappings.is_empty() || state.has_exclusions() {
                return Ok(Progress::Pending);
            }
            state.record = None;
            Ok(Progress::Retired)
        })?
    }
}
