//! A concrete installed Usage with its own local effects and associations.
use super::{
    link::{Binding, Source, SourcePosition},
    view::{Effects, Work},
};
use {
    crate::{
        basis::{
            cage::Published,
            mapping::{
                DeckId, DeckPermit, DeckPublication, Error, NestDestination, NestId, NestOwner,
                NestStorage, Phase, Qualification,
            },
            material::table::CellPage,
            pend::{BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
        },
        utils::{
            identity::treaty::Slot,
            sync::treaty::{TurnMode, TurnWorkspace},
        },
    },
    metal::memory::mmu::{internal::Usage, table::TableProgress},
};
/// Native material held by the one concrete installed-use custody.
pub struct Material<'control, 'scope> {
    pub(crate) root: Usage<'control, 'scope, CellPage>,
    pub(crate) work: Work,
    pub(super) source: SourcePosition,
    pub(super) retired: bool,
}

pub type Custody<'control, 'scope> = super::super::Custody<Material<'control, 'scope>>;

impl<'c, 's> Custody<'c, 's> {
    /// Lend one device page to an exclusive local User. The caller owns
    /// the original register mapping and the prepaid withdrawal position.
    /// If an error leaves the position occupied, withdraw before reuse.
    ///
    /// # Safety
    /// Bind only a qualified device and User with authority over every
    /// register in the page and every reachable effect. Exclude other
    /// entrants, aliases, edits and register users until withdrawal. Keep
    /// the source and stop controls independently accessible if User exits.
    pub unsafe fn lend_registers(
        &mut self,
        registers: &mut metal::memory::access::treaty::register::RegisterWindow<'_>,
        address: metal::model::InternalAddress,
        original: &mut Option<metal::memory::mmu::internal::Translation<CellPage>>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        use metal::{memory::mmu::treaty::LeafAccess, model::ByteLength};
        let bytes = ByteLength::new(metal::memory::mmu::internal::PAGE_BYTES);
        let range = crate::basis::nest::logical_range(address.range(bytes).ok_or(Error::Scope)?);
        if original.is_some()
            || self.payload.root.has_live_peer()
            || self.payload.work.has_preparation()
            || self.payload.work.is_editing()
        {
            return Err(Error::Busy);
        }
        self.check_span_reservation(range)?;
        let binding = self.execution_binding();
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        binding.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let current = binding.check_admission(held)?;
            if self.payload.root.installed().map(|(_, root)| root) != Some(current) {
                return Err(Error::Scope);
            }
            let state = held.access(self.locator().state()).expect("original Nest");
            state.check_placement(self.id(), None, range)?;
            state.allows_new_effect(range)?;
            state.check_reservation(range)
        })??;
        let translation = self
            .payload
            .root
            .prepare_user_translation(
                address,
                registers.physical().start(),
                bytes,
                LeafAccess::ReadWrite,
                mode,
            )
            .map_err(Error::Table)?;
        let retained = original.insert(translation);
        unsafe {
            self.payload
                .root
                .install_user_registers(retained, registers, mode)
        }?;
        Ok(())
    }

    /// # Safety
    /// Supply the position from lend_registers and exclude further User
    /// execution. Keep the register control and retry on any error.
    /// Withdrawal excludes new CPU accesses. Earlier effects still owe drain.
    pub unsafe fn withdraw_registers(
        &mut self,
        original: &mut Option<metal::memory::mmu::internal::Translation<CellPage>>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let retained = original.as_mut().ok_or(Error::Gone)?;
        unsafe { self.payload.root.remove_translation(retained, mode) }?;
        if retained.phase() != metal::memory::mmu::internal::TranslationPhase::Removed {
            return Err(Error::Busy);
        }
        *original = None;
        Ok(())
    }

    /// Prepare a successor against this installed Deck, including after
    /// the boot predecessor has permanently departed.
    ///
    /// # Safety
    /// Retain both roots and lend the original local control exclusively
    /// for each switch. No independent native edit may cross this loan.
    pub unsafe fn prepare_successor<'a, 'b>(
        &self,
        table: &'static OwnedTable<CellPage>,
        id: TableId,
        control: &'a mut metal::memory::mmu::treaty::LocalContext<'b>,
        mode: TurnMode,
    ) -> Result<Usage<'a, 'b, CellPage>, Error> {
        use metal::memory::mmu::internal::LocalTableError;
        unsafe { Usage::prepare_successor(table, id, control, &self.payload.root, mode) }.map_err(
            |error| match error {
                LocalTableError::Switch(e) => Error::Switch(e),
                LocalTableError::Table(e) => Error::Table(e),
            },
        )
    }

    /// # Safety
    /// The permanent lender must retain the whole immutable supervisor
    /// prefix until the last target is withdrawn.
    pub unsafe fn lend_prefix(
        &self,
        target: &mut Usage<'_, '_, CellPage>,
        address: metal::model::InternalAddress,
        mode: TurnMode,
    ) -> Result<(), Error> {
        unsafe { target.inherit(&self.payload.root, address, mode) }.map_err(Error::Table)
    }

    /// # Safety
    /// Exclude target users and preserve the original shared switch path.
    pub unsafe fn pause_local(&mut self) -> Result<(), Error> {
        unsafe { self.payload.root.pause() }.map_err(Error::Switch)
    }
    /// # Safety
    /// Only the original local owner may resume, with both trees retained.
    pub unsafe fn resume_local(&mut self) -> Result<(), Error> {
        unsafe { self.payload.root.resume() }.map_err(Error::Switch)
    }
    pub(crate) fn installed_usage(&self) -> &Usage<'c, 's, CellPage> {
        &self.payload.root
    }

    /// Settle local translations for the exact boot-only predecessor and
    /// relinquish its restore path. RV64 uses Bare for eventual withdrawal.
    ///
    /// # Safety
    /// The caller owns the old tree and the installation. All other hardware
    /// and software users of the old tree must already be gone. The successor
    /// must be independent of the old tables. The caller must qualify the
    /// physical continuation, including code, stacks, vectors and live data,
    /// before any eventual withdrawal to Bare.
    pub unsafe fn retire_boot_predecessor(
        &mut self,
        root: metal::model::PhysicalAddress,
    ) -> Result<(), Error> {
        unsafe { self.payload.root.retire_boot_predecessor(root) }.map_err(Error::Switch)
    }

    /// Claim the exact published successor over this installed original.
    /// The caller retains both roots across native installation and return.
    ///
    /// # Safety
    /// The platform must qualify shared mappings, the active dispatcher
    /// stack and the native receiver for both roots. Keep the original
    /// installation duty through any unconfirmed native effect.
    pub unsafe fn bind_successor<'local>(
        &'local mut self,
        home: Binding,
        target: Binding,
        peer: &'static metal::memory::mmu::internal::Peer,
    ) -> Result<metal::memory::mmu::internal::SharedInstallation<'static, 'local, 's>, Error> {
        let mut workspace = TurnWorkspace::<6>::new();
        let mut plan = workspace.plan();
        home.plan(&mut plan)?;
        target.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| unsafe {
            self.claim_successor(held, home, target, peer)
        })?
    }

    pub(crate) unsafe fn claim_successor<'local>(
        &'local mut self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        home: Binding,
        target: Binding,
        peer: &'static metal::memory::mmu::internal::Peer,
    ) -> Result<metal::memory::mmu::internal::SharedInstallation<'static, 'local, 's>, Error> {
        let original = self.execution_binding();
        if original.link() != home.link() || home.deck() == target.deck() {
            return Err(Error::Scope);
        }
        let (_, installed) = self.payload.root.installed().ok_or(Error::Scope)?;
        if home.check_execution(held)? != installed {
            return Err(Error::Scope);
        }
        target.check_peer(held, peer)?;
        unsafe { peer.bind_over(&mut self.payload.root) }.map_err(Error::Switch)
    }

    /// Publish the exact pair of fixed initial buffers once. An unaccepted
    /// request returns its original empty position.
    ///
    /// # Safety
    /// Own both ordinary RAM pages and retain their backing until all
    /// ordinary Unit and peer duties have ended. Exclude conflicting writers
    /// and Rust references. The initial translations may not be changed.
    pub unsafe fn appoint_boot_words(
        &mut self,
        input: (metal::model::InternalAddress, metal::model::PhysicalRange),
        output: (metal::model::InternalAddress, metal::model::PhysicalRange),
        slot: &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
        mode: TurnMode,
    ) -> Result<
        (),
        (
            &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
            Error,
        ),
    > {
        unsafe { self.appoint_boot_input::<2>(input, output, slot, mode) }
    }
    /// # Safety
    /// Retain the full input and output positions under the conditions of
    /// [Self::appoint_boot_words]. Only two or six input words are accepted.
    pub unsafe fn appoint_boot_input<const N: usize>(
        &mut self,
        input: (metal::model::InternalAddress, metal::model::PhysicalRange),
        output: (metal::model::InternalAddress, metal::model::PhysicalRange),
        slot: &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
        mode: TurnMode,
    ) -> Result<
        (),
        (
            &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
            Error,
        ),
    > {
        let page = match unsafe { self.payload.root.boot_input::<N>(input, output, mode) } {
            Ok(page) => page,
            Err(error) => return Err((slot, Error::Table(error))),
        };
        self.execution_binding()
            .publish_boot_words(page, slot, mode)
    }

    /// # Safety
    /// As for [Self::appoint_boot_words], retaining both entire positions.
    pub unsafe fn appoint_boot_buffers<const N: usize, const O: usize>(
        &mut self,
        input: (metal::model::InternalAddress, metal::model::PhysicalRange),
        output: (metal::model::InternalAddress, metal::model::PhysicalRange),
        slot: &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
        mode: TurnMode,
    ) -> Result<
        (),
        (
            &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
            Error,
        ),
    > {
        let page = match unsafe { self.payload.root.boot_buffers::<N, O>(input, output, mode) } {
            Ok(page) => page,
            Err(error) => return Err((slot, Error::Table(error))),
        };
        self.execution_binding()
            .publish_boot_words(page, slot, mode)
    }

    pub fn qualification(&self) -> &'static Qualification {
        self.execution_binding().qualification()
    }
    pub fn execution_binding(&self) -> Binding {
        Binding::new(self.deck(), self.payload.source)
    }
    pub(crate) fn with_fault_usage<R>(
        &self,
        query: impl FnOnce(crate::basis::mapping::DeckId, &Usage<'_, '_, CellPage>) -> R,
    ) -> R {
        query(self.deck(), &self.payload.root)
    }
    pub fn observe_deck(&self, id: DeckId) -> Result<super::super::RootObservation, Error> {
        if id != self.deck() {
            return Err(Error::Scope);
        }
        self.deck().state().acquire(|state| {
            state.deck(id)?.check_custody(self.position())?;
            Ok(super::super::RootObservation {
                phase: state.deck(id)?.phase(),
                root: self.payload.root.root_id(),
            })
        })?
    }
}
#[derive(Clone, Copy)]
enum Destination<'a> {
    New(NestDestination<'a>),
    Existing(HoldingAccess<NestId>),
}
struct AdmittedUsage {
    deck: DeckId,
    position: Slot,
    source: SourcePosition,
    permit: HoldingAccess<DeckPermit>,
    revoker: BranchRevoker,
    object: Option<Published<NestOwner>>,
}

impl AdmittedUsage {
    fn custody<'c, 's, const E: usize>(
        &self,
        root: Usage<'c, 's, CellPage>,
        effects: &'static mut Effects<E>,
    ) -> Custody<'c, 's> {
        Custody::new(
            self.deck,
            self.position,
            Material {
                root,
                work: effects.bind(),
                source: self.source,
                retired: false,
            },
        )
    }
}

impl NestStorage {
    /// Adopt the actual Usage. Rejection returns both original linear inputs.
    pub fn publish<'c, 's, const E: usize>(
        &'static self,
        destination: NestDestination<'_>,
        root: Usage<'c, 's, CellPage>,
        effects: &'static mut Effects<E>,
        source: &'static Source,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (
            Custody<'c, 's>,
            HoldingAccess<DeckPermit>,
            BranchRevoker,
            Published<NestOwner>,
        ),
        (Usage<'c, 's, CellPage>, &'static mut Effects<E>, Error),
    > {
        match self.admit_usage(&root, source, initial, Destination::New(destination), mode) {
            Ok(admitted) => Ok((
                admitted.custody(root, effects),
                admitted.permit,
                admitted.revoker,
                admitted.object.expect("new Nest publication"),
            )),
            Err(error) => Err((root, effects, error)),
        }
    }
    pub fn attach_local_root<'c, 's, const E: usize>(
        &'static self,
        management: HoldingAccess<NestId>,
        root: Usage<'c, 's, CellPage>,
        effects: &'static mut Effects<E>,
        source: &'static Source,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (Custody<'c, 's>, HoldingAccess<DeckPermit>, BranchRevoker),
        (Usage<'c, 's, CellPage>, &'static mut Effects<E>, Error),
    > {
        match self.admit_usage(
            &root,
            source,
            initial,
            Destination::Existing(management),
            mode,
        ) {
            Ok(admitted) => Ok((
                admitted.custody(root, effects),
                admitted.permit,
                admitted.revoker,
            )),
            Err(error) => Err((root, effects, error)),
        }
    }
    // Borrow the installed root for admission. Only its actual receiver moves the
    // native material, after the protected publication has succeeded.
    fn admit_usage(
        &'static self,
        root: &Usage<'_, '_, CellPage>,
        source: &'static Source,
        initial: DeckPublication,
        destination: Destination<'_>,
        mode: TurnMode,
    ) -> Result<AdmittedUsage, Error> {
        let Some((_, native)) = root.installed() else {
            return Err(Error::State);
        };
        if root.has_live_peer() || root.has_translations() || root.has_pending_edit() {
            return Err(Error::Busy);
        }
        let mut space = TurnWorkspace::<{ 7 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Nest");
        source.plan(&mut plan)?;
        match destination {
            Destination::New(position) => position.plan(&mut plan),
            Destination::Existing(management) => {
                management.plan(&mut plan).map_err(Error::Pend)?;
            }
        }
        initial.plan(&mut plan);
        plan.acquire(mode, |held| {
            let nest = match destination {
                Destination::New(_) => held.access(&self.state).expect("Nest").next_nest(self)?,
                Destination::Existing(grant) => {
                    let nest = grant.resolve_distribution(held).map_err(Error::Pend)?;
                    let state = held.access(&self.state).expect("Nest");
                    let record = state.nest(nest)?;
                    if record.phase != Phase::Living {
                        return Err(Error::Shut);
                    }
                    if !root.supports_window(super::range(record.window().ok_or(Error::State)?)) {
                        return Err(Error::Scope);
                    }
                    nest
                }
            };
            let state = held.access(&self.state).expect("Nest");
            let deck = state.next_deck(nest)?;
            let association = state.prepare_link()?;
            let original = source.prepare(held, deck)?;
            let role = DeckPermit::fixed_management(deck);
            let (permit, revoker, object) = match destination {
                Destination::New(position) => {
                    let (object, grant, revoker) =
                        initial.publish_first(self, position, held, role)?;
                    (grant, revoker, Some(object))
                }
                Destination::Existing(_) => {
                    let (grant, revoker) = initial.publish(self, held, role)?;
                    (grant, revoker, None)
                }
            };
            original.install(held, native);
            let state = held.access(&self.state).expect("Nest");
            let position = Slot::new(0).expect("local custody");
            state.publish_deck(deck, position);
            state.attach_link(association, original.link(), None);
            Ok(AdmittedUsage {
                deck,
                position,
                source: original.position(),
                permit,
                revoker,
                object,
            })
        })?
    }
}

use crate::basis::mapping::SpanId;
use crate::basis::material::table::TableError;
use metal::memory::mmu::internal::{OwnedTable, PAGE_BYTES};
use metal::memory::mmu::table::TableId;
use {
    limen_treaty::model::NestRange,
    metal::model::{ByteLength, InternalAddress},
};
impl Custody<'_, '_> {
    /// Reserve a page-aligned ordinary interval in the exact owned local
    /// root's original unoccupied layout. This trusted owner does not imply
    /// a public NestPermit or a Recoverable Span.
    pub fn reserve_span(&mut self, range: NestRange) -> Result<SpanId, Error> {
        self.reserve_window(range, None)
    }

    /// The trusted caller supplies one contiguous Private interval after
    /// deducting Shared reservations. Only the payload can be mapped.
    pub fn reserve_stack(
        &mut self,
        window: NestRange,
        requested: u64,
    ) -> Result<(SpanId, NestRange), Error> {
        use limen_treaty::model::NestAddress;
        let payload = requested
            .max(metal::processor::treaty::stack::UNIT as u64)
            .checked_next_multiple_of(PAGE_BYTES)
            .ok_or(Error::Scope)?;
        let bytes = payload.checked_add(PAGE_BYTES).ok_or(Error::Scope)?;
        let mut remaining = window;
        let extent = loop {
            let candidate = self
                .locator()
                .state()
                .acquire(|state| state.stack_candidate(remaining, bytes))??;
            let Some(end) = self.payload.root.private_conflict(super::range(candidate)) else {
                break candidate;
            };
            let next = u64::try_from(end).map_err(|_| Error::Capacity)?;
            remaining =
                NestRange::new(NestAddress::new(next), window.end()).ok_or(Error::Capacity)?;
        };
        let start = NestAddress::new(extent.start().get() + PAGE_BYTES);
        let range = NestRange::new(start, extent.end()).ok_or(Error::Scope)?;
        self.reserve_window(extent, Some(start))
            .map(|id| (id, range))
    }

    fn reserve_window(
        &mut self,
        range: NestRange,
        payload: Option<limen_treaty::model::NestAddress>,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let original = self.execution_binding();
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| {
            original.check_open(held)?;
            self.payload.root.installed().ok_or(Error::Scope)?;
            let state = held.access(self.locator().state()).expect("original Nest");
            state.reserve_span(self.id(), range, payload)
        })?
    }

    pub(crate) fn check_span_reservation(&self, range: NestRange) -> Result<(), Error> {
        check_span_alignment(range)?;
        self.locator().state().acquire(|state| {
            let record = state.nest(self.id())?;
            if record.phase != Phase::Living {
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
        placement: Option<SpanId>,
        range: NestRange,
        mode: TurnMode,
    ) -> Result<(), Error> {
        // A reserved span already checked the root's original layout.
        if self.payload.root.has_pending_edit() {
            return Err(Error::Table(TableError::State));
        }
        if placement.is_none()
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
        placement: Option<SpanId>,
        range: NestRange,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if self.payload.work.has_preparation() || self.payload.work.is_editing() {
            return Err(Error::Busy);
        }
        check_span_alignment(range)?;
        self.locator().state().acquire(|state| {
            if state.nest(self.id())?.phase == Phase::Draining {
                return Err(Error::Shut);
            }
            state.check_placement(self.id(), placement, range)?;
            state.allows_new_effect(range)?;
            if placement.is_none() {
                state.check_reservation(range)?;
            }
            Ok::<(), Error>(())
        })??;
        self.check_layout(placement, range, mode)
    }

    /// A private temporary Kernel translation for an exact, issued Plot.
    /// The caller keeps this exclusive custody through confirmed removal.
    pub(crate) fn prepare_construction(
        &mut self,
        span: SpanId,
        address: InternalAddress,
        plot: &crate::utils::allocator::treaty::Plot,
    ) -> Result<metal::memory::mmu::internal::Translation<CellPage>, Error> {
        let physical = plot.physical();
        let range = address.range(physical.length()).ok_or(Error::Scope)?;
        self.check_supply(
            span.into(),
            crate::basis::nest::logical_range(range),
            TurnMode::Fast,
        )?;
        self.payload
            .root
            .prepare_translation(
                address,
                physical.start(),
                physical.length(),
                metal::memory::mmu::treaty::LeafAccess::ReadWrite,
                TurnMode::Fast,
            )
            .map_err(Error::Table)
    }

    /// Locate the next real missing table for this admissible address range.
    pub fn missing_table(
        &self,
        placement: impl Into<Option<SpanId>>,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<Option<usize>, Error> {
        let range = address
            .range(ByteLength::new(PAGE_BYTES))
            .ok_or(Error::Scope)?;
        self.check_supply(
            placement.into(),
            crate::basis::nest::logical_range(range),
            mode,
        )?;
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
        placement: impl Into<Option<SpanId>>,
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
    /// No Span or ordinary Memo authority is manufactured here.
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
            if state.nest(self.id())?.phase == Phase::Draining {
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

use super::root::{OriginalRoot, RootCustody};
use crate::basis::mapping::{DeckOperation, DeckRights};
use metal::memory::mmu::internal::QualifiedRoot;
impl Custody<'_, '_> {
    /// Publish a logical environment with no ordinary Views or processor
    /// associations. The trusted owner supplies a previously withdrawn or
    /// never-installed original tree. Rejection returns that same owner.
    pub fn create_deck(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_deck(
            root,
            initial,
            const {
                DeckRights::new(&[DeckOperation::Inspect, DeckOperation::Shut])
                    .expect("valid Deck rights")
            },
            mode,
        )
    }

    /// Publish the original tree and the first management grant together,
    /// explicitly enabling delegation of fixed-local Unit admission.
    pub fn create_bindable_deck(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_deck(
            root,
            initial,
            const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                ])
                .expect("valid Deck rights")
            },
            mode,
        )
    }

    /// Opt in to independently delegated Unit and ordinary view admission.
    pub fn create_projectable_deck(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_deck(
            root,
            initial,
            const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                    DeckOperation::Project,
                ])
                .expect("valid Deck rights")
            },
            mode,
        )
    }

    /// Also delegate changes to existing fixed-local view revisions.
    pub fn create_editable_deck(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_deck(
            root,
            initial,
            const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                    DeckOperation::Project,
                    DeckOperation::Protect,
                ])
                .expect("valid Deck rights")
            },
            mode,
        )
    }

    /// Issue an explicit initial management grant for this new Deck. It
    /// must carry Shut so the recipient can close admission. Narrower
    /// operation holdings can be derived after publication.
    pub fn create_managed_deck(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: DeckPublication,
        rights: DeckRights,
        mode: TurnMode,
    ) -> Result<
        (RootCustody, HoldingAccess<DeckPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        if !rights.contains(DeckOperation::Shut) || rights.contains(DeckOperation::Associate) {
            return Err((root, Error::Scope));
        }
        let qualification = self.qualification();
        let locator = self.locator();
        let mut original = Some(root);
        let mut space = TurnWorkspace::<6>::new();
        let mut plan = space.plan();
        plan.insert(locator.state()).expect("Nest");
        if let Err(error) = qualification.plan(&mut plan) {
            return Err((original.take().unwrap(), error));
        }
        if let Err(error) = self.nest().plan_origin(&mut plan) {
            return Err((original.take().expect("original root"), error));
        }
        initial.plan(&mut plan);
        let result = plan
            .acquire(mode, |held| {
                qualification.check_open(held)?;
                let id = held
                    .access(locator.state())
                    .expect("Nest")
                    .prepare_deck(locator.id())?;
                let (grant, revoker) =
                    initial.publish(self.nest(), held, DeckPermit { id, rights })?;
                let position = Slot::new(0).expect("one original root");
                held.access(locator.state())
                    .expect("Nest")
                    .publish_deck(id, position);
                let custody = super::super::Custody::new(
                    id,
                    position,
                    OriginalRoot::frozen(original.take().expect("original root"), qualification),
                );
                Ok((custody, grant, revoker))
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        result.map_err(|error| (original.expect("rejected root"), error))
    }
}
