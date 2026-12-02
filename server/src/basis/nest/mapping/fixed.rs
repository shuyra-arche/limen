//! Persistent address relations for a trusted, processor-local Bare CPU.
use super::*;
use crate::basis::{
    cell::Rights,
    nest::{ContextId, ContextPermit, FixedExclusion, Nest, NestLocator, NestManagement},
    pend::{HOLDING_TURNS, HoldingAccess},
};
use limen_treaty::model::{ByteLength, PhysicalAddress};

impl Nest {
    pub fn prepay_fixed_exclusion(
        &self,
        id: ProjectionId,
        permit: crate::basis::pend::HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<FixedExclusion, Error> {
        use crate::basis::pend::HOLDING_TURNS;
        let mut workspace = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            let native = state.fixed_processor(id.context())?;
            if !native.is_current() {
                return Err(Error::Scope);
            }
            if state.record(id.context().nest())?.phase != Phase::Open
                || state.context_phase(id.context())? != Phase::Open
            {
                return Err(Error::Shut);
            }
            if state.fixed_exclusion.is_some() {
                return Err(Error::Capacity);
            }
            let range = state.mappings.original(id.mapping())?.range;
            state
                .projection_retained(id)?
                .then_some(())
                .ok_or(Error::Gone)?;
            state.allows_new_effect(range)?;
            let duty = FixedExclusion {
                projection: id,
                range,
            };
            state.fixed_exclusion = Some(duty);
            Ok(duty)
        })?
    }

    /// Admit an unchanged physical target to the Fixed Context. The caller
    /// owns the platform RAM path and must provide a trusted CPU environment
    /// with no independent user of the original bytes after its Units stop.
    ///
    /// # Safety
    /// Exclude bypasses, conflicting aliases, conflicting accesses and
    /// incompatible cache attributes through original retirement. All
    /// admitted supervisor entries must honor the complete physical grant.
    pub unsafe fn map_fixed(
        &'static self,
        management: HoldingAccess<NestManagement>,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        let input = receiver.discover(access).map_err(Error::Cell)?;
        let physical = input.physical();
        if address.get() != physical.start().get()
            || !matches!(input.rights(), Rights::READ | Rights::READ_WRITE)
        {
            return Err(Error::Scope);
        }
        let range: NestRange = address.range(physical.length()).ok_or(Error::Scope)?.into();
        let qualification = self
            .state
            .acquire(|state| state.cpu_qualification(context))??;
        let mut ws = TurnWorkspace::<{ 5 + 2 * HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.state).expect("Nest");
        input.plan(&mut plan);
        qualification.plan(&mut plan)?;
        management.plan(&mut plan).map_err(Error::Pend)?;
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            if !management
                .resolve(held)
                .map_err(Error::Pend)?
                .owns(context.nest())
            {
                return Err(Error::Scope);
            }
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_project(context)
            {
                return Err(Error::Scope);
            }
            input.check_fixed_ram(held).map_err(Error::Cell)?;
            let state = held.access(&self.state).expect("Nest");
            let native = state.fixed_processor(context)?;
            if state.context_phase(context)? != Phase::Open || !native.is_current() {
                return Err(Error::Shut);
            }
            if *state.context_unit_count(context)? != 0 {
                return Err(Error::Busy);
            }
            if *state.projection_count(context)? >= UNIT_VIEW_LIMIT {
                return Err(Error::Capacity);
            }
            let (position, projection) =
                state.prepare_mapping(context, Placement::Standalone, range, false)?;
            let audience = state.cpu_audience(context, input.audience)?;
            let edge = permit
                .prepare_use(held, projection.target())
                .map_err(Error::Pend)?;
            let access = input
                .accept(held, projection.consumer(), audience)
                .map_err(Error::Cell)?;
            let mut view =
                Projection::installing(input.rights(), access, Some(edge.publish(held)), None);
            view.phase = ProjectionPhase::Active;
            let state = held.access(&self.state).expect("Nest");
            state.publish_mapping(
                position,
                projection,
                Placement::Standalone,
                range,
                input.region(),
                view,
                None,
            );
            Ok(projection)
        })?
    }

    /// Bare has no enforceable per-view protection register. A caller can
    /// confirm the committed rights or unproject and stop every old consumer.
    pub fn protect_fixed(
        &'static self,
        id: ProjectionId,
        revision: u64,
        rights: Rights,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.context().nest());
        let admission = binding.projection_admission(id)?;
        let qualification = self
            .state
            .acquire(|state| state.cpu_qualification(id.context()))??;
        let mut workspace = TurnWorkspace::<{ 3 + 2 * MAX_DEPTH + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Nest owner");
        qualification.plan(&mut plan)?;
        admission.plan(&mut plan)?;
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            qualification.check_open(held)?;
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_protect(id.context())
            {
                return Err(Error::Scope);
            }
            let native = held
                .access(&self.state)
                .expect("Nest")
                .fixed_processor(id.context())?;
            if !native.is_current() {
                return Err(Error::Scope);
            }
            admission.with_view(binding, Backend::InstalledCpu, held, |view, _| {
                let original = view.projection;
                if original.phase != ProjectionPhase::Active {
                    return Err(Error::Shut);
                }
                if original.revision != revision {
                    return Err(Error::State);
                }
                if original.rights != rights {
                    return Err(Error::Scope);
                }
                Ok(())
            })
        })?
    }

    /// Withdraw the original projection at its committed revision. The
    /// original receiver survives its initiating holder and subsequent reuse.
    pub fn unproject_fixed(
        &self,
        id: ProjectionId,
        revision: u64,
        permit: HoldingAccess<ContextPermit>,
        receipt: &'static ProjectionRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Nest owner");
        receipt.plan(&mut plan);
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            state.fixed_processor(id.context())?;
            let view = state.view(id)?.projection;
            if view.revision != revision {
                return Err(Error::State);
            }
            if view
                .retirement
                .is_some_and(|original| !ptr::eq(original, receipt))
            {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, revision)?;
            let mut view = held.access(&self.state).expect("Nest").view(id)?;
            view.projection.retirement = Some(receipt);
            view.remove();
            Ok(())
        })?
    }

    /// Close the original view and attach its one-shot retirement receiver.
    pub fn unmap_fixed(
        &self,
        management: HoldingAccess<NestManagement>,
        id: MappingId,
        receipt: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut ws = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.state).expect("Nest");
        receipt.plan(&mut plan);
        management.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !management
                .resolve(held)
                .map_err(Error::Pend)?
                .owns(id.nest())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            let context = state
                .record(id.nest())?
                .custody
                .installed()
                .ok_or(Error::Scope)?;
            state.fixed_processor(context)?;
            let projection = state.at_endpoints(id, context)?.ok_or(Error::Gone)?;
            let record = state.mappings.original(id)?;
            if record.retirement.is_some_and(|r| !ptr::eq(r, receipt)) {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, ())?;
            let state = held.access(&self.state).expect("Nest");
            state
                .mappings
                .original(id)
                .expect("original Mapping")
                .retirement = Some(receipt);
            state.mappings.close(id)?;
            state.view(projection)?.remove();
            Ok(())
        })?
    }

    /// Keep the original physical use until all associated Units have ended
    /// or cancelled. A software close cannot release it while a Unit lives.
    pub fn advance_fixed(
        &'static self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        let binding = NestLocator::new(self, id.context().nest());
        let range = self.state.acquire(|state| {
            state.fixed_processor(id.context())?;
            Ok::<_, Error>(state.mappings.original(id.mapping())?.range)
        })??;
        let admission = binding.projection_admission(id)?;
        let mut ws = TurnWorkspace::<{ 2 + 2 * MAX_DEPTH }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.state).expect("Nest");
        admission.plan(&mut plan)?;
        let phase = plan.acquire(mode, |held| {
            admission.with_view(binding, Backend::InstalledCpu, held, |view, _| {
                Ok(view.projection.phase)
            })
        })??;
        if phase == ProjectionPhase::Active {
            return Ok(ProjectionProgress::Active);
        }
        if self
            .state
            .acquire(|s| s.context_unit_count(id.context()).map(|n| *n))??
            != 0
        {
            return Ok(ProjectionProgress::Pending);
        }
        // The Removing view rejects every new Unit association. No trusted
        // access can start between observing zero and the original settlement.
        let physical = PhysicalAddress::new(range.start().get())
            .range(ByteLength::new(range.length().get()))
            .ok_or(Error::Scope)?;
        binding.complete_projection_removal(id, range, mode, |view, cell| {
            view.access
                .finish_locked(cell, id.consumer(), physical, view.rights, None)
                .map_err(Error::Cell)
        })
    }
}
