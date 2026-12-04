//! A concrete installed Usage with its own local effects and associations.
use super::{
    association::{Binding, Source, SourceUse},
    projection::{Effects, Work},
};
use crate::{
    basis::{
        cell::table::CellPage,
        nest::{
            ContextId, ContextPermit, ContextPublication, Error, Nest, NestLocator, NestManagement,
            Phase, Qualification,
        },
        pend::{BranchRevoker, HOLDING_TURNS, HoldingAccess},
    },
    metal::{
        identity::treaty::Slot,
        memory::mmu::{internal::Usage, table::TableProgress},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
/// Native material held by the one concrete installed-use custody.
pub struct Material<'control, 'scope> {
    pub(crate) root: Usage<'control, 'scope, CellPage>,
    pub(crate) work: Work,
    pub(super) source: SourceUse,
    pub(super) retired: bool,
}

pub type Custody<'control, 'scope> = super::super::context::Custody<Material<'control, 'scope>>;

impl<'c, 's> Custody<'c, 's> {
    pub(crate) fn installed_usage(&self) -> &Usage<'c, 's, CellPage> {
        &self.payload.root
    }
    pub fn qualification(&self) -> &'static Qualification {
        self.payload.source.source.qualification()
    }
    pub fn execution_binding(&self) -> Binding {
        Binding::new(self.binding(), self.payload.source)
    }
    pub(crate) fn with_fault_usage<R>(
        &self,
        query: impl FnOnce(crate::basis::nest::ContextRef, &Usage<'_, '_, CellPage>) -> R,
    ) -> R {
        query(self.binding(), &self.payload.root)
    }
    pub fn observe_context(
        &self,
        id: ContextId,
    ) -> Result<super::super::context::RootObservation, Error> {
        if id != self.context() {
            return Err(Error::Scope);
        }
        self.binding().state().acquire(|state| {
            state.check_custody(id, self.position())?;
            Ok(super::super::context::RootObservation {
                phase: state.context_phase(id)?,
                root: self.payload.root.root_id(),
            })
        })?
    }
}
impl Nest {
    /// Adopt the actual Usage. Rejection returns both original linear inputs.
    pub fn publish<'c, 's, const E: usize>(
        &'static self,
        root: Usage<'c, 's, CellPage>,
        effects: &'static mut Effects<E>,
        source: &'static Source,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (Custody<'c, 's>, HoldingAccess<ContextPermit>, BranchRevoker),
        (Usage<'c, 's, CellPage>, &'static mut Effects<E>, Error),
    > {
        self.adopt_usage(root, effects, source, initial, None, mode)
    }
    pub fn attach_local_root<'c, 's, const E: usize>(
        &'static self,
        management: HoldingAccess<NestManagement>,
        root: Usage<'c, 's, CellPage>,
        effects: &'static mut Effects<E>,
        source: &'static Source,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (Custody<'c, 's>, HoldingAccess<ContextPermit>, BranchRevoker),
        (Usage<'c, 's, CellPage>, &'static mut Effects<E>, Error),
    > {
        self.adopt_usage(root, effects, source, initial, Some(management), mode)
    }
    fn adopt_usage<'c, 's, const E: usize>(
        &'static self,
        root: Usage<'c, 's, CellPage>,
        effects: &'static mut Effects<E>,
        source: &'static Source,
        initial: ContextPublication,
        management: Option<HoldingAccess<NestManagement>>,
        mode: TurnMode,
    ) -> Result<
        (Custody<'c, 's>, HoldingAccess<ContextPermit>, BranchRevoker),
        (Usage<'c, 's, CellPage>, &'static mut Effects<E>, Error),
    > {
        let Some((_, native)) = root.installed() else {
            return Err((root, effects, Error::State));
        };
        if root.has_live_peer() || root.has_translations() || root.has_pending_edit() {
            return Err((root, effects, Error::Busy));
        }
        let mut space = TurnWorkspace::<{ 6 + HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("Nest");
        if let Err(e) = source.plan(&mut plan) {
            return Err((root, effects, e));
        }
        if let Some(management) = management
            && let Err(e) = management.plan(&mut plan)
        {
            return Err((root, effects, Error::Pend(e)));
        }
        initial.plan(&mut plan);
        let result = plan
            .acquire(mode, |held| {
                let existing = management
                    .map(|grant| {
                        grant
                            .resolve_distribution(held)
                            .map(|g| g.id())
                            .map_err(Error::Pend)
                    })
                    .transpose()?;
                let state = held.access(&self.state).expect("Nest");
                let nest = if let Some(nest) = existing {
                    let record = state.record(nest)?;
                    if record.phase != Phase::Open {
                        return Err(Error::Shut);
                    }
                    if !root.supports_window(super::range(record.domain.ok_or(Error::State)?)) {
                        return Err(Error::Scope);
                    }
                    nest
                } else {
                    state.next_nest(self)?
                };
                let context = state.next_context(nest)?;
                let association = state.prepare_association()?;
                let original = source.prepare(held, context)?;
                let (permit, revoker) =
                    initial.publish(self, held, ContextPermit::fixed_management(context))?;
                original.publish(held);
                original.install(held, native);
                let state = held.access(&self.state).expect("Nest");
                if existing.is_none() {
                    state.publish_nest(nest, None)
                }
                let position = Slot::new(0).expect("local custody");
                state.publish_context(context, position);
                state.attach_association(association, original.id, None);
                Ok((context, position, original, permit, revoker))
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        match result {
            Err(error) => Err((root, effects, error)),
            Ok((context, position, source, permit, revoker)) => Ok((
                Custody::new(
                    NestLocator::new(self, context.nest()),
                    context,
                    position,
                    Material {
                        root,
                        work: Work::with_effects(effects),
                        source,
                        retired: false,
                    },
                ),
                permit,
                revoker,
            )),
        }
    }
}

use crate::basis::cell::table::TableError;
use crate::basis::nest::{Placement, SpanId};
use crate::metal::memory::mmu::internal::{OwnedTable, PAGE_BYTES};
use crate::metal::memory::mmu::table::TableId;
use limen_treaty::model::{ByteLength, InternalAddress, NestRange};
impl Custody<'_, '_> {
    /// Reserve a page-aligned ordinary interval in the exact owned local
    /// root's original unoccupied layout. This trusted owner does not imply
    /// a public NestPermit or a Recoverable Span.
    pub fn reserve_span(&mut self, range: NestRange) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let original = self.execution_binding();
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| {
            original.check_open(held)?;
            self.payload.root.installed().ok_or(Error::Scope)?;
            let state = held.access(self.locator().state()).expect("original Nest");
            state.reserve_plain_span(self.id(), range)
        })?
    }

    pub(crate) fn check_span_reservation(&self, range: NestRange) -> Result<(), Error> {
        check_span_alignment(range)?;
        self.locator().state().acquire(|state| {
            let record = state.record(self.id())?;
            if record.phase != Phase::Open {
                return Err(Error::Shut);
            }
            state.check_reservation(range)
        })??;
        // The exclusive Usage keeps this layout check valid across the
        // Nest Turn acquisition. Never acquire table Turns under the Nest.
        if !self
            .payload
            .root
            .admits_span(super::range(range), TurnMode::Slow)
            .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn check_layout(
        &self,
        placement: Placement,
        range: NestRange,
        mode: TurnMode,
    ) -> Result<(), Error> {
        // A reserved span already checked the root's original layout.
        if self.payload.root.has_pending_edit() {
            return Err(Error::Table(TableError::State));
        }
        if placement == Placement::Standalone
            && !self
                .payload
                .root
                .admits_span(super::range(range), mode)
                .map_err(Error::Table)?
        {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn check_supply(
        &self,
        placement: Placement,
        range: NestRange,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if self.payload.work.has_preparation() || self.payload.work.is_editing() {
            return Err(Error::Busy);
        }
        check_span_alignment(range)?;
        self.locator().state().acquire(|state| {
            if state.record(self.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            placement.check(state, self.id(), range)?;
            state.allows_new_effect(range)?;
            if placement == Placement::Standalone {
                state.check_reservation(range)?;
            }
            Ok::<(), Error>(())
        })??;
        self.check_layout(placement, range, mode)
    }

    /// Locate the next real missing table for this admissible address range.
    pub fn missing_table(
        &self,
        placement: impl Into<Placement>,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<Option<usize>, Error> {
        let range = address
            .range(ByteLength::new(PAGE_BYTES))
            .ok_or(Error::Scope)?;
        self.check_supply(placement.into(), range.into(), mode)?;
        self.payload
            .root
            .missing_table(address, mode)
            .map_err(Error::Table)
    }

    /// Supply all already linked private subtrees required by this range.
    /// Ok transfers the whole original forest before native Make.
    ///
    /// # Safety
    /// The caller exclusively owns the prepared subtrees. Exclude independent
    /// editors and retirement through validation and acceptance. Preserve
    /// their original coherent table RAM and working mappings through root
    /// retirement under the admitted local control.
    pub unsafe fn supply_paths(
        &mut self,
        placement: impl Into<Placement>,
        range: NestRange,
        roots: &[(&'static OwnedTable<CellPage>, TableId)],
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.check_supply(placement.into(), range, mode)?;
        // The actual custody exclusively owns this layout and its translations.
        // No Nest Turn is held across the actual table/Cell commit.
        unsafe {
            self.payload
                .root
                .supply_paths(super::range(range), roots, mode)
        }
        .map_err(Error::Table)
    }

    /// Complete an already accepted table supply even if its Span closed.
    ///
    /// # Safety
    /// Retain the original local context and all table material.
    pub unsafe fn advance_supply(&mut self, mode: TurnMode) -> Result<(), Error> {
        unsafe { self.payload.root.advance_supply(mode) }.map_err(Error::from)
    }

    /// Start removing the deepest empty owned table on this path.
    /// No Span or ordinary Mapping authority is manufactured here.
    ///
    /// # Safety
    /// Keep the original local native context and its actual table RAM
    /// resident until the detached table's original return is settled.
    /// No independent table editor or walker may reach this tree.
    pub unsafe fn begin_prune(
        &mut self,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<Option<TableId>, Error> {
        if self.payload.work.has_preparation() || self.payload.work.is_editing() {
            return Err(Error::Busy);
        }
        self.locator().state().acquire(|state| {
            if state.record(self.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            Ok(())
        })??;
        unsafe { self.payload.root.begin_prune(address, mode) }.map_err(Error::Table)
    }

    /// Complete a previously accepted non-leaf retirement, regardless of
    /// the ordinary admission phase. No new table supply is needed.
    ///
    /// # Safety
    /// Retain the original control and table storage through settlement.
    pub unsafe fn advance_prune(&mut self, mode: TurnMode) -> Result<TableProgress, Error> {
        unsafe { self.payload.root.advance_prune(mode) }.map_err(Error::from)
    }
}
fn check_span_alignment(range: NestRange) -> Result<(), Error> {
    if !range.start().get().is_multiple_of(PAGE_BYTES)
        || !range.end().get().is_multiple_of(PAGE_BYTES)
    {
        return Err(Error::Scope);
    }
    Ok(())
}
