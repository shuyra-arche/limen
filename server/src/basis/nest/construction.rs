//! Publication of an Internal address domain before native installation.
use super::*;
use crate::basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess};

/// Initial authority to create logical Contexts, attach the installed profile
/// and close this exact Nest. Its stable storage pays for closure at publication.
#[derive(Clone, Copy)]
pub struct NestManagement(NestId);

impl NestManagement {
    pub(super) fn owns(self, nest: NestId) -> bool {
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
        self.with_original(nest, id, mode, |_, state| {
            let record = state.record(id)?;
            if !record.worker_attached {
                record.phase = Phase::Draining;
            } else if record.phase == Phase::Open {
                record.phase = Phase::Shutting;
            }

            if let Some(id) = record.owner_context {
                state.close_shared_hart(id)?;
            }
            Ok(())
        })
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
    fn shut_empty(&mut self, id: NestId) -> Result<(), Error> {
        let record = self.record(id)?;
        if record.worker_attached {
            return Err(Error::State);
        }
        record.phase = Phase::Draining;
        Ok(())
    }

    pub(super) fn next_nest(&self, nest: &Nest) -> Result<NestId, Error> {
        if self.record.is_some() || !self.spans.is_empty() || !self.mappings.is_empty() {
            return Err(Error::Busy);
        }
        Ok(NestId {
            scope: ptr::from_ref(nest).addr(),
            generation: Generation::next(self.generation).ok_or(Error::Exhausted)?,
        })
    }

    pub(super) fn publish_nest(
        &mut self,
        original: &'static Nest,
        id: NestId,
        domain: Option<InternalRange>,
    ) {
        self.generation = Some(id.generation);
        self.record = Some(Record {
            original,
            id,
            domain,
            owner_context: None,
            worker_attached: false,
            phase: Phase::Open,
            recoverable_refs: 0,
        });
    }
}

impl Nest {
    /// Publish a page-aligned Internal domain and its first grant in one Turn.
    pub fn publish_empty(
        &'static self,
        domain: InternalRange,
        receiver: &'static DirectSlot<NestManagement>,
        close: &'static NestClose,
        mode: TurnMode,
    ) -> Result<(NestId, HoldingAccess<NestManagement>, BranchRevoker), Error> {
        check_span_alignment(domain)?;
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
                .publish_nest(self, id, Some(domain));
            *held.access(&close.0).expect("preflighted close position") = Some(id);
            Ok((id, grant, revoker))
        })?
    }

    /// Publish an empty Context and its initial independent Inspect/Shut grant.
    pub fn create_empty_context(
        &self,
        management: HoldingAccess<NestManagement>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        self.create_rootless_context(management, receiver, None, mode)
    }

    /// Publish a Fixed Context on its original RV64 Bare processor.
    ///
    /// # Safety
    /// The trusted platform reserves this CPU and domain for cooperative
    /// entries which honor each physical grant. Exclude bypassing users and
    /// retain all code, stack, RAM attributes and independent stop duties.
    #[cfg(target_arch = "riscv64")]
    pub unsafe fn create_fixed_context(
        &self,
        management: HoldingAccess<NestManagement>,
        receiver: &'static DirectSlot<ContextPermit>,
        control: &crate::metal::memory::mmu::treaty::LocalContext<'_>,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        let native = control.current().ok_or(Error::Scope)?;
        self.create_rootless_context(management, receiver, Some(native), mode)
    }

    fn create_rootless_context(
        &self,
        management: HoldingAccess<NestManagement>,
        receiver: &'static DirectSlot<ContextPermit>,
        fixed: Option<Context>,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        let mut space = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        management.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let nest = management.resolve(held).map_err(Error::Pend)?.0;
            let state = held.access(&self.state).expect("original Nest");
            if state.record(nest)?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if let Some(native) = fixed {
                let record = state.record(nest)?;
                if record.worker_attached || record.owner_context.is_some() {
                    return Err(Error::Busy);
                }
                if native.root().is_some() || !native.is_current() {
                    return Err(Error::Scope);
                }
            }
            let id = state
                .contexts
                .as_ref()
                .ok_or(Error::Capacity)?
                .next_id(nest)?;
            let (grant, revoker) = receiver
                .publish(
                    held,
                    if fixed.is_some() {
                        ContextPermit::fixed_management(id)
                    } else {
                        ContextPermit::empty_management(id)
                    },
                )
                .map_err(Error::Pend)?;
            held.access(&self.state)
                .expect("original Nest")
                .contexts
                .as_mut()
                .expect("preflighted directory")
                .publish(id, None);
            if let Some(native) = fixed {
                let state = held.access(&self.state).expect("original Nest");
                state.bind_fixed_processor(id, native);
            }
            Ok((id, grant, revoker))
        })?
    }

    /// After the exact Context closes, any successor can return its logical slot.
    pub fn retire_empty_context(&self, id: ContextId) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.record(id.nest())?;
            if state
                .fixed_exclusion
                .is_some_and(|duty| duty.projection.context() == id)
            {
                return Err(Error::Busy);
            }
            state
                .contexts
                .as_mut()
                .ok_or(Error::Gone)?
                .settle_empty(id)?;
            let record = state.record(id.nest())?;
            if record.owner_context == Some(id) {
                record.owner_context = None;
            }
            Ok(())
        })?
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
                .shut_empty(id)
        })?
    }

    /// Inspect one prepaid position per step. Closing survives loss of its initiator.
    pub fn advance_empty_retirement(&self, id: NestId) -> Result<Progress, Error> {
        let (progress, next) = self.state.acquire(|state| {
            let record = state.record(id)?;
            if record.worker_attached || record.phase != Phase::Draining {
                return Err(Error::State);
            }
            let original = record.original;
            if let Some(context) = record.owner_context {
                state.close_context(context)?;
                if let Some(view) = state.context_projection(context)? {
                    return Ok((Progress::Pending, Some((original, view))));
                }
                if *state.context_unit_count(context)? != 0 || state.has_exclusions() {
                    return Ok((Progress::Pending, None));
                }
                state
                    .contexts
                    .as_mut()
                    .expect("original Context")
                    .settle_empty(context)?;
                state.record(id)?.owner_context = None;
            }
            if state
                .contexts
                .as_mut()
                .is_some_and(ContextIndex::drain_empty)
            {
                return Ok((Progress::Pending, None));
            }
            state.record = None;
            Ok((Progress::Retired, None))
        })??;
        if let Some((original, view)) = next {
            match original.advance_fixed(view, TurnMode::Fast) {
                Ok(_) | Err(Error::Gone) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(progress)
    }

    /// Add a real installed root to the published domain. Existing exact Context
    /// identities and the initial management grant retain their generations.
    pub fn attach_local_root<'control, 'scope>(
        &'static self,
        management: HoldingAccess<NestManagement>,
        root: LocalRoot<'control, 'scope, CellPage>,
        mode: TurnMode,
    ) -> Result<
        (LocalNest<'control, 'scope>, NestIssuer),
        (LocalRoot<'control, 'scope, CellPage>, Error),
    > {
        let accepted = (|| {
            let installed = root.installed().ok_or(Error::State)?;
            if root.has_live_peer() || root.has_translations() || root.has_pending_edit() {
                return Err(Error::Busy);
            }
            let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
            let mut plan = space.plan();
            plan.insert(&self.state).expect("original Nest");
            management.plan(&mut plan).map_err(Error::Pend)?;
            plan.acquire(mode, |held| {
                let id = management.resolve(held).map_err(Error::Pend)?.0;
                let state = held.access(&self.state).expect("original Nest");
                let record = state.record(id)?;
                if record.phase != Phase::Open {
                    return Err(Error::Shut);
                }
                if record.worker_attached || record.owner_context.is_some() {
                    return Err(Error::Busy);
                }
                if !root.supports_window(record.domain.ok_or(Error::State)?) {
                    return Err(Error::Scope);
                }
                let context = state.attach_bootstrap(id, installed)?;
                Ok((
                    Binding::candidate(self, context),
                    state.contexts.as_mut().map(ContextIndex::take_materials),
                ))
            })?
        })();
        match accepted {
            Ok((binding, context_material)) => Ok((
                LocalNest {
                    binding,
                    context_material,
                    root,
                    work: Work::new(),
                    retired: false,
                    scope: core::marker::PhantomData,
                },
                NestIssuer::for_binding(binding),
            )),
            Err(error) => Err((root, error)),
        }
    }
}
