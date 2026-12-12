//! Fixed processor access and unchanged physical ranges.
use {
    crate::{
        basis::{
            cell::{Rights, UseId, UseReceiver},
            nest::{
                CustodyPosition, DeckId, DeckPermit, DeckPublication, Error, Exclusion, Nest,
                NestLocator, NestManagement, Phase, Placement, Progress, ViewId, ViewPhase,
                ViewProgress,
            },
            pend::{BranchRevoker, CHAIN_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
        },
        utils::{
            identity::treaty::Slot,
            sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
        },
    },
    metal::memory::mmu::treaty::{Context, LocalContext},
};
use {
    limen_treaty::model::NestRange,
    metal::model::{ByteLength, InternalAddress, PhysicalAddress},
};

use super::{
    RootObservation,
    internal::link::{Binding, Source, SourceUse},
};

/// The unchanged path remains tied to the exact original control and source.
pub struct Path<'control, 'scope> {
    control: &'control LocalContext<'scope>,
    source: SourceUse,
}

pub type Custody<'control, 'scope> = super::Custody<Path<'control, 'scope>>;

/// Publish one actual fixed path, its source association and its first grant.
///
/// # Safety
/// Reserve the processor and domain for cooperative entries that honor every
/// physical grant. Exclude bypassing accesses. Keep its original RAM attributes,
/// code, stacks and independently discoverable stop duties through retirement.
pub unsafe fn attach<'control, 'scope>(
    nest: &'static Nest,
    management: HoldingAccess<NestManagement>,
    initial: DeckPublication,
    control: &'control LocalContext<'scope>,
    source: &'static Source,
    mode: TurnMode,
) -> Result<
    (
        Custody<'control, 'scope>,
        HoldingAccess<DeckPermit>,
        BranchRevoker,
    ),
    Error,
> {
    let native = control.current().ok_or(Error::Scope)?;
    if native.root().is_some() || !native.is_current() {
        return Err(Error::Scope);
    }
    let mut workspace = TurnWorkspace::<{ 7 + HOLDING_TURNS }>::new();
    let mut pins = [const { None }; 1 * HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    plan.insert(&nest.state).expect("original Nest");
    management.plan(&mut plan).map_err(Error::Pend)?;
    initial.plan(&mut plan);
    source.plan(&mut plan)?;
    plan.acquire(mode, |held| {
        let grant = management.resolve_distribution(held).map_err(Error::Pend)?;
        let state = held.access(&nest.state).expect("original Nest");
        let id = state.prepare_context(grant.id())?;
        let association = state.prepare_link()?;
        let original = source.prepare(held, id)?;
        if control.current() != Some(native) || !native.is_current() {
            return Err(Error::Scope);
        }
        let (permit, revoker) = initial.publish(nest, held, DeckPermit::fixed_management(id))?;
        original.publish(held);
        original.install(held, native);
        let local = Slot::new(0).expect("one original path");
        let state = held.access(&nest.state).expect("original Nest");
        state.publish_context(id, local);
        state.attach_link(association, original.id, None);
        Ok((
            Custody::new(
                NestLocator::new(nest, id.nest()),
                id,
                local,
                Path {
                    control,
                    source: original,
                },
            ),
            permit,
            revoker,
        ))
    })?
}

impl Custody<'_, '_> {
    fn native(&self) -> Result<Context, Error> {
        let native = self.retained_binding().native()?;
        if self.payload.control.current() != Some(native)
            || native.root().is_some()
            || !native.is_current()
        {
            return Err(Error::Scope);
        }
        Ok(native)
    }

    /// The borrowed original control cannot be reinstalled while this custody
    /// lives. Its retained source relation remains evidence for stopping old
    /// software subjects even after admission or the current CPU changes.
    fn retained_native_held(&self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        let native = self.retained_binding().native_held(held, false)?;
        let state = held.access(self.locator().state()).expect("original Nest");
        self.check(state)?;
        state.association(self.payload.source.id)?;
        if native.root().is_some() {
            return Err(Error::Scope);
        }
        Ok(native)
    }

    fn native_held(&self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        let native = self.retained_native_held(held)?;
        if self.payload.control.current() != Some(native) || !native.is_current() {
            return Err(Error::Scope);
        }
        Ok(native)
    }

    fn retained_binding(&self) -> Binding {
        Binding::new(self.binding(), self.payload.source)
    }

    pub fn execution_binding(&self) -> Result<Binding, Error> {
        self.native()?;
        self.locator()
            .state()
            .acquire(|state| self.check(state))??;
        Ok(self.retained_binding())
    }

    pub fn observe_deck(&self, context: DeckId) -> Result<RootObservation, Error> {
        if context != self.context() {
            return Err(Error::Scope);
        }
        self.locator().state().acquire(|state| {
            self.check(state)?;
            Ok(RootObservation {
                phase: state.deck_phase(context)?,
                root: None,
            })
        })?
    }

    /// Actual stopped members and original exclusions must settle before the
    /// source's native control and exact logical custody can be released.
    pub fn advance_context_retirement(&mut self, mode: TurnMode) -> Result<Progress, Error> {
        let logical = self.locator();
        let context = self.context();
        let phase = logical.state().acquire(|state| {
            self.check(state)?;
            state.begin_deck_retirement(context)
        })??;
        if phase != Phase::Draining {
            return Ok(Progress::Pending);
        }
        if let Some(projection) = logical
            .state()
            .acquire(|state| state.deck_view(context))??
        {
            self.advance_projection(projection, mode)?;
            return Ok(Progress::Pending);
        }
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(logical.state()).expect("original Nest");
        self.payload.source.source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.retained_native_held(held)?;
            let state = held.access(logical.state()).expect("original Nest");
            self.check(state)?;
            if state.has_deck_exclusions(context) {
                return Ok(Progress::Pending);
            }
            if state.deck_has_units(context)? {
                return Ok(Progress::Pending);
            }
            if state.deck_view(context)?.is_some() || state.deck_links(context)?.count() != 1 {
                return Ok(Progress::Pending);
            }
            let association = state.link_position(self.payload.source.id)?;
            state.detach_link(association, self.payload.source.id);
            self.payload.source.release(held);
            let state = held.access(logical.state()).expect("original Nest");
            state.finish_deck_custody(context, self.position())?;
            Ok(Progress::Retired)
        })?
    }
}

impl Custody<'_, '_> {
    /// Prepay a disjoint range using the original unchanged physical path.
    /// The shared logical directory owns the range, not the native control.
    pub fn prepay_exclusion(
        &self,
        id: ViewId,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<Exclusion, Error> {
        if id.context() != self.context() {
            return Err(Error::Scope);
        }
        let binding = self.locator();
        let mut workspace = TurnWorkspace::<{ 3 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 1 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        self.payload.source.source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            self.native_held(held)?;
            let state = held.access(binding.state()).expect("original Nest");
            self.check(state)?;
            let source = self.payload.source.id.source();
            state.prepay_disjoint_exclusion(id, source)
        })?
    }

    /// Only the original resident path, after all its software subjects have
    /// ended, may discharge this exact retained address obligation.
    pub fn settle_exclusion(&self, duty: Exclusion) -> Result<(), Error> {
        let context = duty.projection.context();
        if context != self.context() {
            return Err(Error::Scope);
        }
        let binding = self.locator();
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        self.payload.source.source.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            self.retained_native_held(held)?;
            let state = held.access(binding.state()).expect("original Nest");
            state.check_exclusion(duty)?;
            self.check(state)?;
            if self.payload.source.id.source() != duty.source {
                return Err(Error::Scope);
            }
            if state.deck_has_units(context)? {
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
    pub unsafe fn map(
        &self,
        management: HoldingAccess<NestManagement>,
        context: DeckId,
        permit: HoldingAccess<DeckPermit>,
        address: InternalAddress,
        receiver: &'static UseReceiver,
        access: UseId,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        if context != self.context() {
            return Err(Error::Scope);
        }
        let input = receiver.discover_access(access).map_err(Error::Cell)?;
        let physical = input.physical();
        if address.get() != physical.start().get()
            || !matches!(input.rights(), Rights::READ | Rights::READ_WRITE)
        {
            return Err(Error::Scope);
        }
        let range: NestRange = crate::basis::nest::logical_range(
            address.range(physical.length()).ok_or(Error::Scope)?,
        );
        let binding = self.locator();
        let qualification = self.payload.source.source.qualification();
        let mut ws = TurnWorkspace::<{ 6 + 3 * HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = ws.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("Nest");
        input.plan_access(&mut plan).map_err(Error::Cell)?;
        self.payload.source.source.plan(&mut plan)?;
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
            input.check_fixed_ram(held).map_err(Error::Cell)?;
            let state = held.access(binding.state()).expect("Nest");
            if state.deck_phase(context)? != Phase::Living {
                return Err(Error::Shut);
            }
            if state.deck_unit_count(context)? != 0 {
                return Err(Error::Busy);
            }
            if state.view_count(context)? >= crate::basis::nest::view::UNIT_VIEW_LIMIT {
                return Err(Error::Capacity);
            }
            super::view::publish_map(
                self.binding(),
                Placement::Standalone,
                range,
                &input,
                qualification,
                None,
                Some(permit),
                None,
                CustodyPosition::new(context, self.position()),
                None,
                false,
                held,
                |held| self.native_held(held),
                |_, _, _| crate::basis::nest::view::Installation::Complete,
            )
        })?
    }

    /// Bare has no enforceable per-view protection register. A caller can
    /// confirm the committed rights or unproject and stop every old consumer.
    pub fn protect(
        &self,
        id: ViewId,
        revision: u64,
        rights: Rights,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if id.context() != self.context() {
            return Err(Error::Scope);
        }
        let binding = self.locator();
        let admission = binding.view_admission(id)?;
        let qualification = self.payload.source.source.qualification();
        let mut workspace = TurnWorkspace::<{ 4 + 2 * CHAIN_TURNS + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("Nest owner");
        self.payload.source.source.plan(&mut plan)?;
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
            self.check(held.access(binding.state()).expect("Nest"))?;
            let native = self.native_held(held)?;
            if !native.is_current() {
                return Err(Error::Scope);
            }
            admission.with_refreshed_view(binding, held, qualification, |view, _| {
                let original = view.projection();
                if original.phase() != ViewPhase::Active {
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
    pub fn advance_projection(&self, id: ViewId, mode: TurnMode) -> Result<ViewProgress, Error> {
        if id.context() != self.context() {
            return Err(Error::Scope);
        }
        let binding = self.locator();
        let range = binding.state().acquire(|state| {
            self.check(state)?;
            Ok::<_, Error>(state.memo_range(id.mapping())?)
        })??;
        let admission = binding.view_admission(id)?;
        let qualification = self.payload.source.source.qualification();
        let mut ws = TurnWorkspace::<{ 4 + 2 * CHAIN_TURNS }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = ws.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("Nest");
        self.payload.source.source.plan(&mut plan)?;
        admission.plan(&mut plan)?;
        let phase = plan.acquire(mode, |held| {
            self.check(held.access(binding.state()).expect("Nest"))?;
            self.retained_native_held(held)?;
            admission.with_refreshed_view(binding, held, qualification, |view, _| {
                Ok(view.projection().phase())
            })
        })??;
        if phase == ViewPhase::Active {
            return Ok(ViewProgress::Active);
        }
        if binding.has_deck_units(id.context())? {
            return Ok(ViewProgress::Pending);
        }
        // The Removing view rejects every new Unit association. No trusted
        // access can start between observing zero and the original settlement.
        let physical = PhysicalAddress::new(range.start().get())
            .range(ByteLength::new(range.length().get()))
            .ok_or(Error::Scope)?;
        let rights = binding
            .state()
            .acquire(|state| Ok::<_, Error>(state.view_observation(id)?.rights))??;
        binding.settle_projection(id, range, None, physical, rights, mode)
    }
}
