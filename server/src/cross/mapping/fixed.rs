//! Fixed processor access and unchanged physical ranges.
use crate::{
    basis::{
        cell::{AccessId, AccessPreparation, Rights},
        nest::{
            ContextId, ContextPermit, ContextRef, Error, Exclusion, Nest, NestLocator,
            NestManagement, ProjectionId, ProjectionPhase, ProjectionProgress,
        },
        pend::{HOLDING_TURNS, HoldingAccess, MAX_DEPTH},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};
use limen_treaty::model::{ByteLength, InternalAddress, NestRange, PhysicalAddress};

impl Nest {
    /// Prepay a disjoint range using the original unchanged physical path.
    /// The shared logical directory owns the range, not the native control.
    pub fn prepay_fixed_exclusion(
        &'static self,
        id: ProjectionId,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<Exclusion, Error> {
        let binding = NestLocator::new(self, id.context().nest());
        let mut workspace = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(binding.state()).expect("original Nest");
            if !state.fixed_processor(id.context())?.is_current() {
                return Err(Error::Scope);
            }
            let source = state.fixed_source(id.context())?;
            state.prepay_disjoint_exclusion(id, source)
        })?
    }

    /// Only the original resident path, after all its software subjects have
    /// ended, may discharge this exact retained address obligation.
    pub fn settle_fixed_exclusion(&'static self, duty: Exclusion) -> Result<(), Error> {
        let context = duty.projection.context();
        let binding = NestLocator::new(self, context.nest());
        binding.state().acquire(|state| {
            state.check_exclusion(duty)?;
            if !state.fixed_processor(context)?.is_current()
                || state.fixed_source(context)? != duty.source
            {
                return Err(Error::Scope);
            }
            if state.context_has_units(context)? {
                return Err(Error::Busy);
            }
            state.settle_exclusion(duty)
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
        let binding = NestLocator::new(self, context.nest());
        let qualification = ContextRef::candidate(self, context).qualification()?;
        let mut ws = TurnWorkspace::<{ 5 + 2 * HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        plan.insert(binding.state()).expect("Nest");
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
            let state = held.access(binding.state()).expect("Nest");
            let native = state.fixed_processor(context)?;
            if !native.is_current() {
                return Err(Error::Shut);
            }
            binding.publish_fixed_view(context, permit, range, &input, held)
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
        let qualification = ContextRef::candidate(self, id.context()).qualification()?;
        let mut workspace = TurnWorkspace::<{ 3 + 2 * MAX_DEPTH + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("Nest owner");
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
                .access(binding.state())
                .expect("Nest")
                .fixed_processor(id.context())?;
            if !native.is_current() {
                return Err(Error::Scope);
            }
            admission.with_view(binding, held, qualification, |view, _| {
                let original = view.projection;
                if original.phase() != ProjectionPhase::Active {
                    return Err(Error::Shut);
                }
                if original.revision() != revision {
                    return Err(Error::State);
                }
                if original.rights() != rights {
                    return Err(Error::Scope);
                }
                Ok(())
            })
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
        let range = binding.state().acquire(|state| {
            state.fixed_processor(id.context())?;
            Ok::<_, Error>(state.mapping_range(id.mapping())?)
        })??;
        let admission = binding.projection_admission(id)?;
        let qualification = ContextRef::candidate(self, id.context()).qualification()?;
        let mut ws = TurnWorkspace::<{ 3 + 2 * MAX_DEPTH }>::new();
        let mut plan = ws.plan();
        plan.insert(binding.state()).expect("Nest");
        qualification.plan(&mut plan)?;
        admission.plan(&mut plan)?;
        let phase = plan.acquire(mode, |held| {
            binding.require_processor(held, id.context())?;
            admission.with_view(binding, held, qualification, |view, _| {
                Ok(view.projection.phase())
            })
        })??;
        if phase == ProjectionPhase::Active {
            return Ok(ProjectionProgress::Active);
        }
        if binding.has_context_units(id.context())? {
            return Ok(ProjectionProgress::Pending);
        }
        // The Removing view rejects every new Unit association. No trusted
        // access can start between observing zero and the original settlement.
        let physical = PhysicalAddress::new(range.start().get())
            .range(ByteLength::new(range.length().get()))
            .ok_or(Error::Scope)?;
        binding.settle_fixed_projection(id, range, physical, mode)
    }
}
