//! Address-space ownership, Context associations and projection retirement.
//! The trusted Kernel owner holds the actual installed root. No ordinary
//! DELETE authority, general Mapping or remote residency is inferred here.

use core::ptr;

use limen_treaty::model::{ByteLength, InternalAddress, NestRange};

/// Locate a target in a source window after checking the original Nest interval.
pub(crate) fn relative_source_range(
    span: NestRange,
    target: NestRange,
    granule: limen_treaty::model::PageSize,
) -> Result<limen_treaty::model::ByteRange, Error> {
    use limen_treaty::model::ByteOffset;
    if !span.covers(target) || !span.start().get().is_multiple_of(granule.get()) {
        return Err(Error::Scope);
    }
    let offset = target.start().distance(span.start()).ok_or(Error::Scope)?;
    ByteOffset::new(offset.get())
        .range(target.length())
        .ok_or(Error::Scope)
}

/// Native CPU operations independently admit geometry, permissions and the
/// installed root before a logical proposal can have any effect.
pub(crate) fn cpu_range(range: NestRange) -> limen_treaty::model::InternalRange {
    limen_treaty::model::InternalRange::new(
        InternalAddress::new(range.start().get()),
        InternalAddress::new(range.end().get()),
    )
    .expect("nonempty original range")
}

mod authority;
mod construction;
mod exclusion;
pub use construction::{NestClose, NestManagement};
pub use exclusion::{Exclusion, ExclusionStorage, FixedExclusion};
pub(in crate::basis) mod identity;
pub use identity::{AssociationId, ContextId, NestId, QualificationId, RequesterSlotId};
mod qualification;
pub use qualification::Qualification;
mod context;
pub use context::{
    AssociationStorage, ContextClose, ContextObservation, ContextOperation, ContextPermit,
    ContextPublication, ContextRights, ContextStorage, CpuContextSlot, CpuProgress, CpuUse,
    CustodyPosition, DeviceRoot, DeviceStorage, MemberStorage, ProcessorSource, ProcessorStorage,
    RequesterAssociation, RequesterBinding, RequesterControl, RequesterMembers,
    RequesterPairObservation, RequesterPeer, RequesterProgress, RequesterSlot,
};
use context::{ContextIndex, Custody, DeviceMaterial, Materials};
pub(crate) mod mapping;
pub(crate) use mapping::{MappingSource, UNIT_VIEW_LIMIT};
mod recovery;
#[cfg(target_arch = "riscv64")]
pub(crate) use recovery::FaultTarget;
#[cfg(target_arch = "riscv64")]
pub use recovery::{FaultNotice, delivery};
pub use recovery::{
    RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, RecoveryObservation,
    RecoveryRequestId, RecoveryRequests, RecoveryStorage,
};
mod retirement;
mod span;
pub use authority::{NestReserve, RevocationProgress};
pub use mapping::{
    CpuEffects, MappingId, MappingObservation, MappingStorage, Placement, ProjectRequest,
    ProjectionId, ProjectionObservation, ProjectionPhase, ProjectionProgress, ProjectionStorage,
    ProtectRequest,
};
use mapping::{MappingIndex, ProjectionIndex, Work};
pub use retirement::{
    MappingRetired, MappingRetirement, ProjectionRetired, ProjectionRetirement, ProtectCompletion,
    ProtectId, ProtectOutcome,
};
use span::SpanIndex;
pub use span::{SpanId, SpanObservation, SpanPhase, SpanStorage};

use crate::basis::{
    cell::{
        self,
        table::{CellPage, MaterialError, TableError},
    },
    pend::{self, UseTarget},
};

use crate::metal::{
    identity::treaty::{Generation, Key},
    memory::mmu::{
        internal::{LocalTableError, OwnedTable, PAGE_BYTES, Usage},
        table::{TableId, TableProgress},
        treaty::{Context, SwitchError},
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnWorkspace},
};

impl NestId {
    fn use_target<K: 'static>(key: Key<Self>) -> UseTarget {
        let owner = key.scope();
        UseTarget::new::<K>(owner.scope, owner.generation, key.slot(), key.generation())
    }

    fn use_identity<K: 'static>(self, target: UseTarget) -> Option<Key<Self>> {
        let (slot, generation) = target.identity::<K>(self.scope, self.generation)?;
        Some(Key::new(self, slot, generation))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    Open,
    Shutting,
    Draining,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Pending,
    Retired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    /// Explicit Internal address window when supplied at construction.
    pub domain: Option<NestRange>,
    pub phase: Phase,
    pub recoverable_refs: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    #[cfg(target_arch = "riscv64")]
    Delivery(delivery::Error),
    Acquire(TurnAcquireError),
    Table(TableError),
    Switch(SwitchError),
    Device(crate::metal::memory::mmu::treaty::device::Error),
    Cell(cell::Error),
    Flat(crate::basis::flat::Error),
    Pend(pend::Error),
    Busy,
    Capacity,
    Conflict,
    Gone,
    Shut,
    Scope,
    State,
    Exhausted,
}

impl From<crate::metal::memory::mmu::treaty::device::Error> for Error {
    fn from(error: crate::metal::memory::mmu::treaty::device::Error) -> Self {
        use crate::metal::memory::mmu::treaty::device::Error as Native;
        match error {
            Native::Scope => Self::Scope,
            Native::State => Self::State,
            native => Self::Device(native),
        }
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<LocalTableError<MaterialError>> for Error {
    fn from(error: LocalTableError<MaterialError>) -> Self {
        match error {
            LocalTableError::Table(error) => Self::Table(error),
            LocalTableError::Switch(error) => Self::Switch(error),
        }
    }
}

/// Stable storage for the original Nest. Its identity remains discoverable
/// during Draining until the original whole-tree returns are acknowledged.
pub struct Nest {
    state: TurnLock<State>,
}

pub(crate) struct State {
    fixed_exclusion: Option<FixedExclusion>,
    exclusions: &'static mut [Option<Exclusion>],
    recovery: &'static mut [Option<recovery::Recovery>],
    requests: &'static mut [recovery::request::Entry],
    generation: Option<Generation>,
    record: Option<Record>,
    contexts: ContextIndex,
    associations: context::association::Associations,
    members: Option<context::members::Members>,
    projection_index: ProjectionIndex,

    spans: SpanIndex,
    mappings: MappingIndex,
}

/// Exclusive custody of the installed profile or the caller's native directory.
#[derive(Clone, Copy, Eq, PartialEq)]
enum DirectoryLease {
    Available,
    Fixed(ContextId),
    Held(Option<ContextId>),
}

impl DirectoryLease {
    fn worker_held(self) -> bool {
        matches!(self, Self::Held(_))
    }

    fn installed(self) -> Option<ContextId> {
        match self {
            Self::Fixed(id) | Self::Held(Some(id)) => Some(id),
            _ => None,
        }
    }
}

struct Record {
    original: &'static Nest,
    id: NestId,
    custody: DirectoryLease,
    domain: Option<NestRange>,
    phase: Phase,
    recoverable_refs: usize,
}

impl State {
    fn check_reservation(&self, range: NestRange) -> Result<(), Error> {
        if self
            .record
            .as_ref()
            .and_then(|r| r.domain)
            .is_some_and(|domain| !domain.covers(range))
        {
            return Err(Error::Scope);
        }
        self.allows_new_effect(range)?;
        if self.mappings.overlaps(range) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    fn record(&mut self, id: NestId) -> Result<&mut Record, Error> {
        self.record
            .as_mut()
            .filter(|record| record.id == id)
            .ok_or(Error::Gone)
    }

    pub(crate) fn retain(
        &mut self,
        binding: ContextRef,
        processor: usize,
        unit: crate::basis::unit::UnitId,
    ) -> Result<ExecutionRef, Error> {
        let record = self.record(binding.id())?;
        if record.phase != Phase::Open {
            return Err(Error::Shut);
        }
        let count = record
            .recoverable_refs
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        let (phase, native) = self.execution_context(binding.context(), true)?;
        if phase != Phase::Open {
            return Err(Error::Shut);
        }
        if native.processor() != processor || !native.is_current() {
            return Err(Error::Scope);
        }
        let position = self
            .members
            .as_mut()
            .map(|members| members.insert(binding.context(), unit))
            .transpose()?;
        self.record(binding.id())
            .expect("checked Nest")
            .recoverable_refs = count;
        *self
            .context_unit_count(binding.context())
            .expect("original Context") += 1;
        Ok(ExecutionRef { binding, position })
    }

    pub(crate) fn release(
        &mut self,
        id: ContextId,
        unit: crate::basis::unit::UnitId,
        position: Option<Key<usize>>,
    ) -> Result<(), Error> {
        let count = self
            .record(id.nest())?
            .recoverable_refs
            .checked_sub(1)
            .ok_or(Error::State)?;
        if *self.context_unit_count(id)? == 0 {
            return Err(Error::State);
        }
        match (&mut self.members, position) {
            (Some(members), Some(position)) => members.remove(position, id, unit)?,
            (None, None) => {}
            _ => return Err(Error::State),
        }
        *self.context_unit_count(id).expect("original Context") -= 1;
        self.record(id.nest())
            .expect("checked Nest")
            .recoverable_refs = count;
        Ok(())
    }
}

/// A non-cloneable execution-lifetime relation. Only Unit publication can
/// commit it; the original Ended commit explicitly consumes its count.
pub(crate) struct ExecutionRef {
    binding: ContextRef,
    position: Option<Key<usize>>,
}

impl ExecutionRef {
    pub(crate) fn context(&self) -> ContextId {
        self.binding.context()
    }

    pub(crate) fn binding(&self) -> ContextRef {
        self.binding
    }
    pub(crate) fn position(&self) -> Option<Key<usize>> {
        self.position
    }
}

/// Locates the Nest itself, independently of its Contexts and native owners.
#[derive(Clone, Copy)]
pub(crate) struct NestLocator {
    slot: &'static Nest,
    id: NestId,
}

impl NestLocator {
    pub(crate) fn new(slot: &'static Nest, id: NestId) -> Self {
        Self { slot, id }
    }

    pub(crate) fn id(self) -> NestId {
        self.id
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        &self.slot.state
    }
}

/// Copyable locator for one generational Context in its original Nest.
/// Actual execution requires a live association and an admitted Unit.
#[derive(Clone, Copy)]
pub(crate) struct ContextRef {
    nest: NestLocator,
    position: Key<()>,
}

impl ContextRef {
    /// Only a candidate until the original Bind grant, Unit and Nest are
    /// checked jointly. A caller-supplied identity alone does not admit a Unit.
    pub(crate) fn candidate(nest: &'static Nest, context: ContextId) -> Self {
        Self {
            nest: NestLocator::new(nest, context.nest()),
            position: context.directory_position(),
        }
    }

    pub(crate) fn id(self) -> NestId {
        self.nest.id()
    }

    pub(crate) fn context(self) -> ContextId {
        ContextId::at(self.nest.id(), self.position)
    }

    pub(crate) fn state(self) -> &'static TurnLock<State> {
        self.nest.state()
    }

    #[cfg(target_arch = "riscv64")]
    pub(crate) fn owner(self) -> &'static Nest {
        self.nest.slot
    }
    pub(crate) fn qualification(self) -> Result<&'static Qualification, Error> {
        self.state()
            .acquire(|state| state.cpu_qualification(self.context()))?
    }

    pub(crate) fn native(self) -> Result<Context, Error> {
        self.state()
            .acquire(|state| Ok(state.execution_context(self.context(), false)?.1))?
    }

    pub(crate) fn check_current(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original Nest protection");
        if state.record(self.id())?.phase == Phase::Draining {
            return Err(Error::Shut);
        }
        let (phase, native) = state.execution_context(self.context(), false)?;
        if phase == Phase::Draining {
            return Err(Error::Shut);
        }
        if !native.is_current() {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl Nest {
    pub fn new<
        const S: usize,
        const M: usize,
        const P: usize,
        const C: usize,
        const N: usize,
        const D: usize,
        const A: usize,
    >(
        spans: &'static mut SpanStorage<S>,
        mappings: &'static mut MappingStorage<M>,
        projections: &'static mut ProjectionStorage<P>,
        contexts: &'static mut ContextStorage<C>,
        processors: &'static mut ProcessorStorage<N>,
        devices: &'static mut DeviceStorage<D>,
        associations: &'static mut AssociationStorage<A>,
    ) -> Result<Self, Error> {
        let mappings = MappingIndex::new(mappings)?;
        let projection_index = ProjectionIndex::new(projections)?;
        let contexts = ContextIndex::new(contexts, processors, devices)?;
        let associations = context::association::Associations::new(associations)?;
        Ok(Self {
            state: TurnLock::new(State {
                fixed_exclusion: None,
                exclusions: &mut [],
                recovery: &mut [],
                requests: &mut [],
                generation: None,
                record: None,
                contexts,
                associations,
                members: None,
                projection_index,
                spans: SpanIndex::new(spans)?,
                mappings,
            }),
        })
    }

    /// Accept an already installed root with its original execution
    /// qualification and publish the first Context grant in the same Turn.
    /// Rejection returns the original Usage intact.
    pub fn publish<'control, 'scope, const E: usize>(
        &'static self,
        root: Usage<'control, 'scope, CellPage>,
        effects: &'static mut CpuEffects<E>,
        source: &'static ProcessorSource,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (
            CpuWorker<'control, 'scope>,
            super::pend::HoldingAccess<ContextPermit>,
            super::pend::BranchRevoker,
        ),
        (
            Usage<'control, 'scope, CellPage>,
            &'static mut CpuEffects<E>,
            Error,
        ),
    > {
        if root.has_live_peer() || root.has_translations() || root.has_pending_edit() {
            return Err((root, effects, Error::Busy));
        }
        let Some((_, context)) = root.installed() else {
            return Err((root, effects, Error::State));
        };
        let mut workspace = TurnWorkspace::<6>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Nest");
        if let Err(error) = source.plan(&mut plan) {
            return Err((root, effects, error));
        }
        initial.plan(&mut plan);
        let published = plan
            .acquire(mode, |held| {
                let state = held.access(&self.state).expect("original Nest");
                let id = state.next_nest(self)?;
                let context_id = state.contexts.next_id(id)?;
                let association = state.prepare_association()?;
                let original_source = source.prepare(held, context_id)?;
                let (permit, revoker) =
                    initial.publish(held, ContextPermit::fixed_management(context_id))?;
                original_source.publish(held);
                let state = held.access(&self.state).expect("original Nest");
                state.publish_nest(self, id, None);
                state.attach_installed(
                    context_id,
                    context,
                    source.qualification(),
                    association,
                    original_source.id,
                );
                Ok((
                    context_id,
                    original_source,
                    Some(state.contexts.take_materials()),
                    permit,
                    revoker,
                ))
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        match published {
            Ok((id, original_source, context_material, permit, revoker)) => {
                let locator = NestLocator::new(self, id.nest());
                Ok((
                    NestWorker {
                        context_material,
                        locator,
                        native: InstalledCpu::adopt(locator, id, root, effects, original_source),
                        scope: core::marker::PhantomData,
                    },
                    permit,
                    revoker,
                ))
            }
            Err(error) => Err((root, effects, error)),
        }
    }

    pub fn observe(&self, id: NestId) -> Result<Observation, Error> {
        self.state.acquire(|state| {
            let record = state.record(id)?;
            Ok(Observation {
                domain: record.domain,
                phase: record.phase,
                recoverable_refs: record.recoverable_refs,
            })
        })?
    }
}

/// The installed CPU usage and its outstanding local translation work move
/// together. External-only workers do not reserve a CPU edit or CPU exit flag.
pub struct InstalledCpu<'control, 'scope> {
    source: context::association::SourceUse,
    root: Usage<'control, 'scope, CellPage>,
    work: Work,
    retired: bool,
}

impl<'control, 'scope> InstalledCpu<'control, 'scope> {
    fn adopt<const E: usize>(
        locator: NestLocator,
        context: ContextId,
        root: Usage<'control, 'scope, CellPage>,
        effects: &'static mut CpuEffects<E>,
        source: context::association::SourceUse,
    ) -> Custody<Self> {
        let native = Self {
            source,
            root,
            work: Work::new(effects.slots()),
            retired: false,
        };
        let position =
            crate::metal::identity::treaty::Slot::new(0).expect("primary CPU custody position");
        Custody::new(locator, context, position, native)
    }
}

/// Exclusive worker for the caller-prepaid native material directory. A CPU
/// worker also owns the original installation and the uncommitted leaf work
/// needed to cancel or finish its edits. An external worker holds no CPU root.
/// Retiring the installation can precede returning the directory. The worker
/// retains the latter until the remaining contexts and original exits settle.
#[must_use]
pub struct NestWorker<'control, 'scope, R> {
    context_material: Option<Materials>,
    locator: NestLocator,
    native: R,
    scope: core::marker::PhantomData<(&'control (), &'scope ())>,
}

pub type CpuWorker<'control, 'scope> =
    NestWorker<'control, 'scope, Custody<InstalledCpu<'control, 'scope>>>;

impl<R> NestWorker<'_, '_, R> {
    pub(crate) fn locator(&self) -> NestLocator {
        self.locator
    }

    pub(crate) fn device_material(
        &mut self,
        context: ContextId,
    ) -> Result<Option<&mut DeviceMaterial>, Error> {
        let position = self.locator.material_position(context)?;
        Ok(self
            .context_material
            .as_mut()
            .and_then(|materials| materials.device_mut(context, position)))
    }

    pub fn id(&self) -> NestId {
        self.locator.id()
    }
}

impl<'control, 'scope> CpuWorker<'control, 'scope> {
    pub(crate) fn installed_usage(&self) -> &Usage<'control, 'scope, CellPage> {
        &self.native.payload.root
    }
}

impl CpuWorker<'_, '_> {
    pub fn context(&self) -> ContextId {
        self.binding().context()
    }

    pub fn qualification(&self) -> &'static Qualification {
        self.native.payload.source.source.qualification()
    }

    pub(crate) fn binding(&self) -> ContextRef {
        ContextRef {
            nest: self.locator,
            position: self.native.context().directory_position(),
        }
    }

    /// Reserve a page-aligned ordinary interval in the exact owned local
    /// root's original unoccupied layout. This trusted owner does not imply
    /// a public NestPermit or a Recoverable Span.
    pub fn reserve_span(&mut self, range: NestRange) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        self.locator.state().acquire(|state| {
            let record = state.record(self.id())?;
            if record.phase != Phase::Open {
                return Err(Error::Shut);
            }
            state.check_reservation(range)?;
            state.spans.reserve(self.id(), range)
        })?
    }

    pub(crate) fn check_span_reservation(&self, range: NestRange) -> Result<(), Error> {
        check_cpu_span_alignment(range)?;
        self.locator.state().acquire(|state| {
            let record = state.record(self.id())?;
            if record.phase != Phase::Open {
                return Err(Error::Shut);
            }
            state.check_reservation(range)
        })??;
        // The exclusive Usage keeps this layout check valid across the
        // Nest Turn acquisition. Never acquire table Turns under the Nest.
        if !self
            .native
            .payload
            .root
            .admits_span(cpu_range(range), TurnMode::Slow)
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
        if self.native.payload.root.has_pending_edit() {
            return Err(Error::Table(TableError::State));
        }
        if placement == Placement::Standalone
            && !self
                .native
                .payload
                .root
                .admits_span(cpu_range(range), mode)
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
        if self.native.payload.work.prepared.is_some() || self.native.payload.work.active.is_some()
        {
            return Err(Error::Busy);
        }
        check_cpu_span_alignment(range)?;
        self.locator.state().acquire(|state| {
            if state.record(self.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            placement.check(state, self.id(), range)?;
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
        self.native
            .payload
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
        // The trusted NestWorker is the exclusive Span/translation editor.
        // No Nest Turn is held across the actual table/Cell commit.
        unsafe {
            self.native
                .payload
                .root
                .supply_paths(cpu_range(range), roots, mode)
        }
        .map_err(Error::Table)
    }

    /// Complete an already accepted table supply even if its Span closed.
    ///
    /// # Safety
    /// Retain the original local context and all table material.
    pub unsafe fn advance_supply(&mut self, mode: TurnMode) -> Result<(), Error> {
        unsafe { self.native.payload.root.advance_supply(mode) }.map_err(Error::from)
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
        if self.native.payload.work.prepared.is_some() || self.native.payload.work.active.is_some()
        {
            return Err(Error::Busy);
        }
        self.locator.state().acquire(|state| {
            if state.record(self.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            Ok(())
        })??;
        unsafe { self.native.payload.root.begin_prune(address, mode) }.map_err(Error::Table)
    }

    /// Complete a previously accepted non-leaf retirement, regardless of
    /// the ordinary admission phase. No new table supply is needed.
    ///
    /// # Safety
    /// Retain the original control and table storage through settlement.
    pub unsafe fn advance_prune(&mut self, mode: TurnMode) -> Result<TableProgress, Error> {
        unsafe { self.native.payload.root.advance_prune(mode) }.map_err(Error::from)
    }

    pub fn observe_span(&self, id: SpanId) -> Result<SpanObservation, Error> {
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            state.spans.observe(id)
        })?
    }

    pub fn begin_release_span(&mut self, id: SpanId) -> Result<(), Error> {
        self.locator.state().acquire(|state| {
            state.record(self.id())?;
            state.spans.close(id)
        })?
    }

    pub fn finish_release_span(&mut self, id: SpanId) -> Result<(), Error> {
        if self.locator.state().acquire(|state| {
            if state.spans.observe(id)?.phase != SpanPhase::Shutting {
                return Err(Error::State);
            }
            Ok(state.recovery.iter().flatten().any(|r| r.id == id))
        })?? {
            self.settle_recovery_source(id, TurnMode::Slow)?;
        }
        let authorization = self.locator.state().acquire(|state| {
            state.record(self.id())?;
            state.spans.authorization(id)
        })??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(self.locator.state()).expect("original Nest");
        if let Some(original) = authorization {
            original.plan_branch(&mut plan);
        }
        plan.acquire(TurnMode::Slow, |held| {
            let state = held.access(self.locator.state()).expect("original Nest");
            state.record(self.id())?;
            let span = state.spans.observe(id)?;
            if span.phase != SpanPhase::Shutting {
                return Err(Error::State);
            }
            if state.mappings.overlaps(span.range)
                || self.native.payload.work.prepared.is_some()
                || self.native.payload.root.has_pending_edit()
            {
                return Err(Error::Busy);
            }
            if let Some(original) = authorization {
                original.unregister(held).map_err(Error::Pend)?;
            }
            held.access(self.locator.state())
                .expect("original Nest")
                .spans
                .settle(id)
                .expect("preflighted Span settlement");
            Ok(())
        })?
    }

    /// Trusted platform closure; ordinary Nest DELETE capability is a
    /// separate admission contract. Existing references remain valid.
    pub fn begin_delete(&mut self) -> Result<(), Error> {
        self.locator.state().acquire(|state| {
            let record = state.record(self.id())?;
            match record.phase {
                Phase::Open => record.phase = Phase::Shutting,
                Phase::Shutting => {}
                Phase::Draining => return Err(Error::State),
            }

            if let Some(id) = record.custody.installed() {
                state.close_shared_hart(id)?;
            }
            Ok(())
        })?
    }

    pub fn begin_drain(&mut self) -> Result<(), Error> {
        self.locator.state().acquire(|state| {
            let record = state.record(self.id())?;
            if record.phase == Phase::Draining {
                return Ok(());
            }
            if record.phase != Phase::Shutting {
                return Err(Error::State);
            }
            if record.recoverable_refs != 0 {
                return Err(Error::Busy);
            }
            let installed = record.custody.installed();
            record.phase = Phase::Draining;
            if let Some(id) = installed {
                state.close_context(id)?;
            }
            Ok(())
        })?
    }

    /// Advance a bounded original retirement step. A local root withdrawal
    /// does not remove the instance. Only the original root owner's complete
    /// tree settlement can authorize removing it from stable storage.
    ///
    /// # Safety
    /// The trusted platform has ended every independent use of this root
    /// except the actual restore path. Keep both working mappings and the
    /// original exclusive control live until native withdrawal is settled.
    /// The receiving NestWorker remains resident through all outstanding
    /// table-page Return duties. No other owner may use its private tables.
    pub unsafe fn advance_retirement(&mut self) -> Result<Progress, Error> {
        if self.native.payload.retired {
            return Ok(Progress::Retired);
        }
        self.locator.state().acquire(|state| {
            let record = state.record(self.id())?;
            if record.phase != Phase::Draining || record.recoverable_refs != 0 {
                return Err(Error::Busy);
            }
            Ok(())
        })??;
        if self.native.payload.root.has_pending_supply() {
            unsafe { self.advance_supply(TurnMode::Slow) }?;
            return Ok(Progress::Pending);
        }
        if self.native.payload.root.has_pending_prune() {
            unsafe { self.advance_prune(TurnMode::Slow) }?;
            return Ok(Progress::Pending);
        }
        if self.native.payload.work.prepared.is_some() {
            self.cancel_preparation(TurnMode::Slow)?;
            return Ok(Progress::Pending);
        }
        // Visit independently owned obligations even if a native owner is
        // still waiting for a processor exit or a requester drain.
        let contexts_pending = self.context_material.is_some() && self.drain_contexts()?;
        let (mapping, span, indexed) = self.locator.state().acquire(|state| {
            state.record(self.id())?;
            let mapping = state.mappings.next_retirement();
            if let Some(id) = mapping {
                state.mappings.close(id)?;
            }
            let span = state
                .spans
                .next_retirement()
                .and_then(|(id, phase, range)| {
                    (phase == SpanPhase::Open || !state.mappings.overlaps(range))
                        .then_some((id, phase))
                });
            Ok::<_, Error>((
                mapping,
                span,
                !state.mappings.is_empty() || !state.spans.is_empty(),
            ))
        })??;
        if let Some((span, phase)) = span {
            match phase {
                SpanPhase::Open => self.begin_release_span(span)?,
                SpanPhase::Shutting
                    if self.native.payload.work.prepared.is_none()
                        && self.native.payload.work.active.is_none() =>
                {
                    self.finish_release_span(span)?
                }
                SpanPhase::Shutting => (),
            }
        }
        if let Some(mapping) = self
            .native
            .payload
            .work
            .active
            .as_ref()
            .map(|work| work.id().mapping())
            .or(mapping)
        {
            self.begin_unmap(mapping)?;
            if let Some(id) = self
                .locator
                .state()
                .acquire(|state| state.at_endpoints(mapping, self.context()))??
            {
                unsafe { self.advance_projection(id, TurnMode::Slow) }?;
            }
        }
        if contexts_pending || indexed {
            return Ok(Progress::Pending);
        }
        let units_remaining = self.locator.state().acquire(|state| {
            let installed = state.record(self.id())?.custody.installed();
            match installed {
                Some(id) => Ok::<_, Error>(*state.context_unit_count(id)? != 0),
                None => Ok(false),
            }
        })??;
        if units_remaining {
            return Ok(Progress::Pending);
        }
        // Draining closes new admission. Never retain the Nest Turn across
        // native root installation or an independently protected refund.
        if unsafe { self.native.payload.root.advance_retirement(TurnMode::Slow) }
            .map_err(Error::from)?
            == TableProgress::Pending
        {
            return Ok(Progress::Pending);
        }
        self.locator.state().acquire(|state| {
            if state.has_exclusions() {
                return Ok(Progress::Pending);
            }
            let record = state.record(self.id())?;
            assert_eq!(record.phase, Phase::Draining);
            assert_eq!(record.recoverable_refs, 0);
            assert!(state.spans.is_empty());
            assert!(state.mappings.is_empty());
            if state.record(self.id())?.custody.installed() == Some(self.context()) {
                state.retire_installed(self.context(), self.native.payload.source)?;
            }
            if let Some(material) = self.context_material.take() {
                state.contexts.return_materials(material);
            }
            state.record = None;
            self.native.payload.retired = true;
            Ok::<_, Error>(Progress::Retired)
        })?
    }
}

fn check_cpu_span_alignment(range: NestRange) -> Result<(), Error> {
    if !range.start().get().is_multiple_of(PAGE_BYTES)
        || !range.end().get().is_multiple_of(PAGE_BYTES)
    {
        return Err(Error::Scope);
    }
    Ok(())
}
