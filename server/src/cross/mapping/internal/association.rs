//! Original source positions own native residency, peer offers and tree returns.
use super::projection::{Editor, Effects, Work};
use crate::{
    basis::{
        cell::table::CellPage,
        nest::{
            AssociationId, ContextId, ContextPermit, ContextRef, Error, Nest, Phase,
            ProjectRequest, ProjectionId, ProjectionProgress, ProtectRequest, Qualification,
            RecoveryAttempt, RecoveryInput, RequesterSlotId,
        },
    },
    metal::{
        identity::treaty::Generation,
        memory::mmu::{
            internal::{Peer, QualifiedRoot, usage::Control as NativeControl},
            table::TableId,
            treaty::{Context, LocalContext},
        },
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use core::{cell::RefCell, num::NonZeroUsize, ptr};

pub(super) enum Residence {
    Offered {
        processor: usize,
        tree: QualifiedRoot<CellPage>,
    },
    Starting(usize),
    Installed(Context),
    Withdrawing(usize),
    Returned(QualifiedRoot<CellPage>),
}
#[derive(Clone, Copy)]
pub(super) struct PeerUse {
    pub(super) native: &'static Peer,
    pub(super) association: AssociationId,
}
pub(super) struct SourceState {
    generation: Option<Generation>,
    original: Option<AssociationId>,
    pub(super) residence: Option<Residence>,
    pub(super) peers: [Option<PeerUse>; 2],
}
/// The permanent source slot uses its original Turn for generation and handoff.
/// No native material or return position is stored in the logical Nest.
pub struct Source {
    qualification: &'static Qualification,
    pub(super) state: TurnLock<SourceState>,
}
#[derive(Clone, Copy)]
pub(crate) struct SourceUse {
    pub(crate) id: AssociationId,
    pub(crate) source: &'static Source,
}
impl Source {
    pub const fn new(qualification: &'static Qualification) -> Self {
        Self {
            qualification,
            state: TurnLock::new(SourceState {
                generation: None,
                original: None,
                residence: None,
                peers: [None; 2],
            }),
        }
    }
    pub fn qualification(&self) -> &'static Qualification {
        self.qualification
    }
    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        plan.insert(&self.state).map_err(|_| Error::Capacity)?;
        Ok(())
    }
    pub(crate) fn prepare(
        &'static self,
        held: &mut TurnAccess<'_>,
        context: ContextId,
    ) -> Result<SourceUse, Error> {
        self.qualification.check_open(held)?;
        let state = held.access(&self.state).expect("original source");
        if state.original.is_some() || state.residence.is_some() {
            return Err(Error::Busy);
        }
        let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
        Ok(SourceUse {
            source: self,
            id: AssociationId {
                context,
                generation,
                source: RequesterSlotId {
                    qualification: self.qualification.id(),
                    slot: NonZeroUsize::new(ptr::from_ref(self).addr()).expect("stable source"),
                },
            },
        })
    }
}
impl SourceUse {
    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) {
        let state = held.access(&self.source.state).expect("original source");
        assert!(state.original.replace(self.id).is_none());
        state.generation = Some(self.id.generation);
    }
    pub(super) fn state<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut SourceState, Error> {
        let state = held.access(&self.source.state).expect("original source");
        if state.original != Some(self.id) {
            return Err(Error::Gone);
        }
        Ok(state)
    }
    pub(crate) fn install(self, held: &mut TurnAccess<'_>, native: Context) {
        self.state(held).expect("original source").residence = Some(Residence::Installed(native));
    }
    pub(crate) fn release(self, held: &mut TurnAccess<'_>) {
        let state = self.state(held).expect("original source");
        assert!(state.peers.iter().all(Option::is_none));
        state.residence = None;
        state.original = None;
    }
    pub(super) fn reap(self, logical: ContextRef, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let peers = self.state(held)?.peers;
        for (i, peer) in peers.into_iter().enumerate() {
            if let Some(peer) = peer
                && peer.native.returned()
            {
                let state = held.access(logical.state()).expect("Nest");
                let slot = state.association_position(peer.association)?;
                state.detach_association(slot, peer.association);
                self.state(held)?.peers[i] = None;
            }
        }
        Ok(())
    }
    pub(super) fn close_peers(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        for peer in self.state(held)?.peers.iter().flatten() {
            peer.native.close();
        }
        Ok(())
    }
}
/// A retained actual execution source, paired with its exact logical relation.
/// It cannot be constructed from a Context identifier or observation.
#[derive(Clone, Copy)]
pub struct Binding {
    pub(crate) logical: ContextRef,
    pub(crate) original: SourceUse,
}
impl Binding {
    pub(crate) fn new(logical: ContextRef, original: SourceUse) -> Self {
        Self { logical, original }
    }
    pub(crate) fn context(self) -> ContextId {
        self.logical.context()
    }
    pub(crate) fn qualification(self) -> &'static Qualification {
        self.original.source.qualification()
    }
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(self.logical.state())
            .map_err(|_| Error::Capacity)?;
        self.original.source.plan(plan)
    }
    pub(crate) fn native_held(
        self,
        held: &mut TurnAccess<'_>,
        admitting: bool,
    ) -> Result<Context, Error> {
        let state = self.original.state(held)?;
        let native = match state.residence {
            Some(Residence::Installed(native)) => native,
            _ => return Err(Error::Scope),
        };
        if let Some((peer, native)) = state
            .peers
            .iter()
            .flatten()
            .find_map(|peer| peer.native.native_here().map(|n| (peer.native, n)))
        {
            if admitting && peer.closing() {
                return Err(Error::Shut);
            }
            return Ok(native);
        }
        Ok(native)
    }
    pub(crate) fn native(self) -> Result<Context, Error> {
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| self.native_held(held, false))?
    }
    pub(crate) fn check_retained(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.logical.check_retained(held)?;
        self.original.state(held)?;
        held.access(self.logical.state())
            .expect("Nest")
            .association(self.original.id)?;
        Ok(())
    }
    pub(crate) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.check_retained(held)?;
        self.logical.check_open(held)?;
        self.qualification().check_open(held)
    }
    pub(crate) fn check_continuation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.check_retained(held)?;
        self.logical.check_continuation(held)?;
        self.qualification().check_open(held)
    }

    pub(crate) fn check_admission(self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        self.check_open(held)?;
        self.current_held(held)
    }

    pub(crate) fn check_execution(self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        self.check_continuation(held)?;
        self.current_held(held)
    }

    fn current_held(self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        let (fixed, shared) = {
            let state = self.original.state(held)?;
            let Some(Residence::Installed(native)) = state.residence else {
                return Err(Error::Scope);
            };
            (
                native.root().is_none(),
                state
                    .peers
                    .iter()
                    .flatten()
                    .any(|peer| !peer.native.returned()),
            )
        };
        if fixed {
            self.logical.check_open(held)?;
        }
        let state = held.access(self.logical.state()).expect("Nest");
        state.association(self.original.id)?;
        // Only these actual native paths require every retained view to be
        // stable before dispatch. Ordinary independent admission keeps its
        // original per-view checks and their error contract.
        if fixed || shared {
            state.check_shared_dispatch(self.context())?;
        }
        let native = self.native_held(held, true)?;
        if !native.is_current() {
            return Err(Error::Scope);
        }
        Ok(native)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Use {
    Offered(usize),
    Starting(usize),
    Installed(usize),
    Withdrawing(usize),
    Returned,
}
impl SourceUse {
    pub(super) fn observe(self) -> Result<Option<Use>, Error> {
        self.source.state.acquire(|state| {
            if state.original != Some(self.id) {
                return Err(Error::Gone);
            }
            Ok(state.residence.as_ref().map(|residence| match residence {
                Residence::Offered { processor, .. } => Use::Offered(*processor),
                Residence::Starting(p) => Use::Starting(*p),
                Residence::Installed(c) => Use::Installed(c.processor()),
                Residence::Withdrawing(p) => Use::Withdrawing(*p),
                Residence::Returned(_) => Use::Returned,
            }))
        })?
    }
}

pub(crate) enum Gate {
    Open,
    Retained,
    DrainProjection(crate::basis::nest::ProjectionId),
    Closed,
}
pub(crate) struct Association {
    binding: Binding,
    processor: usize,
}
impl Association {
    pub(crate) fn context(&self) -> ContextId {
        self.binding.context()
    }
    pub(crate) fn binding(&self) -> ContextRef {
        self.binding.logical
    }
    pub(crate) fn execution_binding(&self) -> Binding {
        self.binding
    }
    pub(crate) fn claim(
        nest: &'static crate::basis::nest::Nest,
        id: ContextId,
        source: &'static Source,
        processor: usize,
        receive: impl FnOnce(Self, QualifiedRoot<CellPage>),
    ) -> Result<(), Error> {
        let logical = ContextRef::candidate(nest, id);
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(logical.state()).expect("Nest");
        source.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            source.qualification().check_open(held)?;
            logical.check_open(held)?;
            let state = held.access(&source.state).expect("source");
            let original = SourceUse {
                source,
                id: state
                    .original
                    .filter(|original| original.context() == id)
                    .ok_or(Error::Gone)?,
            };
            if !matches!(state.residence,Some(Residence::Offered{processor:p,..}) if p==processor) {
                return Err(Error::Scope);
            }
            let state = held.access(logical.state()).expect("Nest");
            state.check_custody(id, crate::metal::identity::treaty::Slot::new(0).unwrap())?;
            let position = state.prepare_association()?;
            let Some(Residence::Offered { tree, .. }) = original.state(held)?.residence.take()
            else {
                unreachable!()
            };
            receive(
                Self {
                    binding: Binding::new(logical, original),
                    processor,
                },
                tree,
            );
            original.state(held)?.residence = Some(Residence::Starting(processor));
            held.access(logical.state())
                .expect("Nest")
                .attach_association(position, original.id, None);
            Ok(())
        })?
    }
    pub(crate) fn observe<R>(&self, native: impl FnOnce() -> R) -> Result<(Phase, R), Error> {
        self.binding.logical.state().acquire(|state| {
            state.association(self.binding.original.id)?;
            Ok((state.context_phase(self.context())?, native()))
        })?
    }
    pub(crate) fn return_tree(
        &self,
        tree: impl FnOnce() -> QualifiedRoot<CellPage>,
    ) -> Result<(), Error> {
        let logical = self.binding.logical;
        let original = self.binding.original;
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.binding.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast,|held|{
            let state=held.access(logical.state()).expect("Nest");
            let position=state.association_position(original.id)?;
            let residence=&original.state(held)?.residence;
            if !matches!(residence,Some(Residence::Starting(p)|Residence::Withdrawing(p)) if *p==self.processor){return Err(Error::State)}
            original.state(held)?.residence=Some(Residence::Returned(tree()));
            held.access(logical.state()).expect("Nest").detach_association(position,original.id);
            Ok(())
        })?
    }
    pub(crate) fn gate(
        &self,
        control: &mut NativeControl<CellPage>,
        editing: Option<crate::basis::nest::ProjectionId>,
    ) -> Result<Gate, Error> {
        let installed = control
            .installed()
            .map(|root| {
                root.installed()
                    .map(|(_, current)| current)
                    .ok_or(Error::Scope)
            })
            .transpose()?;
        let logical = self.binding.logical;
        let original = self.binding.original;
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.binding.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            let open = self.binding.qualification().is_open(held);
            let state = held.access(logical.state()).expect("Nest");
            let parent = state.record(logical.id())?.phase;
            let phase = state.context_phase(self.context())?;
            if open && parent == Phase::Open && phase == Phase::Open {
                original.state(held)?.residence = Some(match installed {
                    Some(native) => Residence::Installed(native),
                    None => Residence::Starting(self.processor),
                });
                control.claim_step(true);
                return Ok(Gate::Open);
            }
            if installed.is_some() && state.context_has_units(self.context())? {
                return Ok(Gate::Retained);
            }
            if let Some(id) = editing.or(state.context_projection(self.context())?) {
                state.remove_projection(id)?;
                return Ok(Gate::DrainProjection(id));
            }
            let position = state.association_position(original.id)?;
            state.close_association(position);
            original.state(held)?.residence = Some(Residence::Withdrawing(self.processor));
            control.claim_step(false);
            Ok(Gate::Closed)
        })?
    }
}

// The actual root supports one primary and two peer sources. Basis only
// exposes its complete logical association list, independent of that bound.
fn shared_associations(
    state: &mut crate::basis::nest::State,
    context: ContextId,
    qualification: &'static Qualification,
) -> Result<
    [Option<(
        AssociationId,
        crate::basis::nest::context::association::Stage,
    )>; 3],
    Error,
> {
    let count = state.context_association_count(context)?;
    let mut snapshot = [None; 3];
    let mut entries = state.context_associations(context)?;
    for entry in &mut snapshot {
        let Some((_, original)) = entries.next() else {
            break;
        };
        if original.id.source().qualification() != qualification.id() || original.grant.is_some() {
            return Err(Error::Scope);
        }
        *entry = Some((original.id, original.stage));
    }
    if entries.next().is_some() || snapshot.iter().flatten().count() != count {
        return Err(Error::Busy);
    }
    Ok(snapshot)
}

/// The exact shared-root membership observed before an offer is attempted.
#[must_use]
pub struct PreparedSharedOffer<const P: usize, const U: usize> {
    context: ContextId,
    views: crate::basis::nest::mapping::ContextViews<P>,
    associations: [Option<(
        AssociationId,
        crate::basis::nest::context::association::Stage,
    )>; 3],
    members: (usize, Option<[Option<crate::basis::unit::UnitId>; U]>),
}

impl super::Custody<'_, '_> {
    /// Capture the retained projection, source and Unit membership for one offer.
    pub fn prepare_shared_offer<const P: usize, const U: usize>(
        &self,
    ) -> Result<PreparedSharedOffer<P, U>, Error> {
        let context = self.context();
        let qualification = self.qualification();
        let views = self.binding().context_views::<P>(qualification)?;
        self.locator().state().acquire(|state| {
            Ok(PreparedSharedOffer {
                context,
                views,
                associations: shared_associations(state, context, qualification)?,
                members: state.shared_members::<U>(context)?,
            })
        })?
    }

    /// Offer the installed tree to an additional CPU. The root retains two secondary positions.
    ///
    /// # Safety
    /// Qualify the peer for all trusted mappings, attributes and code in the
    /// original tree. Preserve every resident CPU working environment. The peer
    /// runs admitted Units only and can fence and stop independently. Quiesce
    /// users across native edits until the original revision commits.
    ///
    /// P and U are the caller's prepaid projection and member bounds.
    /// TURNS must cover the full union of dependencies before any new offer.
    #[cfg(limen_cooperative)]
    pub unsafe fn share_installed_context<const P: usize, const U: usize, const TURNS: usize>(
        &mut self,
        offer: PreparedSharedOffer<P, U>,
        processor: usize,
        slot: &'static mut core::mem::MaybeUninit<crate::metal::memory::mmu::internal::Peer>,
    ) -> Result<&'static crate::metal::memory::mmu::internal::Peer, Error> {
        // One Nest, one qualification, and the existing bounded recovery,
        // Cell and two continuous grant paths per retained projection.
        let needed = P
            .checked_mul(4 + 2 * crate::basis::pend::MAX_DEPTH)
            .and_then(|count| count.checked_add(3))
            .ok_or(Error::Capacity)?;
        if TURNS < needed {
            return Err(Error::Capacity);
        }
        let binding = self.locator();
        let context = self.context();
        let qualification = self.qualification();
        if offer.context != context {
            return Err(Error::Scope);
        }
        let PreparedSharedOffer {
            views,
            associations: original_associations,
            members: original_members,
            ..
        } = offer;
        let mut space = TurnWorkspace::<TURNS>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        views.plan(&mut plan)?;
        self.payload.source.source.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            views.validate_shared(self.binding(), held)?;
            let state = held.access(binding.state()).expect("original Nest");
            if state.record(binding.id())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if shared_associations(state, context, qualification)? != original_associations
                || state.shared_members::<U>(context)? != original_members
            {
                return Err(Error::Busy);
            }
            self.payload.source.reap(self.binding(), held)?;
            let state = held.access(binding.state()).expect("Nest");
            let association_slot = state.prepare_association()?;
            if state.context_phase(self.context())? != Phase::Open {
                return Err(Error::Shut);
            }
            let (index, peer) = self
                .payload
                .root
                .share(processor, slot)
                .map_err(Error::Switch)?;
            let id = AssociationId {
                context: self.context(),
                source: RequesterSlotId {
                    qualification: qualification.id(),
                    slot: core::num::NonZeroUsize::new(core::ptr::from_ref(peer).addr())
                        .expect("permanent peer slot"),
                },
                generation: crate::metal::identity::treaty::Generation::FIRST,
            };
            let returned = self.payload.source.state(held)?.peers[index].replace(PeerUse {
                native: peer,
                association: id,
            });
            let state = held.access(binding.state()).expect("Nest");
            state.attach_association(association_slot, id, None);
            if let Some(original) = returned {
                // The original peer may return between the reap and the native offer.
                let position = state
                    .association_position(original.association)
                    .expect("original returned peer");
                state.detach_association(position, original.association);
            }
            Ok(peer)
        })?
    }
}

type Control = &'static mut LocalContext<'static>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Pending,
    Installed,
    Returned,
}

struct Resident {
    control: NativeControl<CellPage>,
    owner: Option<Association>,
    work: Work,
}

/// Prepaid processor-local storage. The scheduler retains this static slot,
/// including the control during unconfirmed writes, independently of a Unit.
/// RefCell and the native control keep it local to the original processor.
pub struct ContextSlot {
    resident: RefCell<Resident>,
}

impl ContextSlot {
    pub fn new<const E: usize>(control: Control, effects: &'static mut Effects<E>) -> Self {
        Self::from_control(NativeControl::new(control), effects)
    }

    fn from_control<const E: usize>(
        control: NativeControl<CellPage>,
        effects: &'static mut Effects<E>,
    ) -> Self {
        Self {
            resident: RefCell::new(Resident {
                control,
                owner: None,
                work: Work::with_effects(effects),
            }),
        }
    }

    /// Keep one supervisor firmware subtree resident during this CPU's use
    /// of an independent owned tree. The target acquires and removes the
    /// loan locally while its successor is inactive.
    ///
    /// # Safety
    /// The pointer names the identity-mapped original CR3 page. Its
    /// selected subtree and effective attributes preserve code, stacks,
    /// exception entries and all working data through every installation.
    /// The platform keeps it stable until the last withdrawal on this slot.
    #[cfg(target_arch = "x86_64")]
    pub unsafe fn with_firmware_branch<const E: usize>(
        control: Control,
        original: core::ptr::NonNull<u64>,
        index: usize,
        effects: &'static mut Effects<E>,
    ) -> Self {
        Self::from_control(
            unsafe { NativeControl::with_firmware_branch(control, original, index) },
            effects,
        )
    }

    /// Receive an offered frozen tree into the resident slot. No native write
    /// is attempted here. The caller must own the original processor control.
    pub fn claim(
        &'static self,
        nest: &'static Nest,
        id: ContextId,
        source: &'static Source,
    ) -> Result<(), Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        if local.owner.is_some() {
            return Err(Error::Busy);
        }
        let current = local.control.idle_context().ok_or(Error::State)?;
        if !current.is_current() {
            return Err(Error::Scope);
        }
        let processor = current.processor();
        Association::claim(nest, id, source, processor, |original, tree| {
            local.control.receive(tree);
            local.owner = Some(original);
        })
    }

    pub(crate) fn observe_root(&self, id: ContextId) -> Result<(Phase, Option<TableId>), Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.context() == id)
            .ok_or(Error::Gone)?;
        original.observe(|| local.control.root_id())
    }

    pub fn observe_context(
        &self,
        id: ContextId,
    ) -> Result<super::super::context::RootObservation, Error> {
        let (phase, root) = self.observe_root(id)?;
        Ok(super::super::context::RootObservation { phase, root })
    }

    fn with_editor<R>(
        &self,
        context: ContextId,
        apply: impl FnOnce(&mut Editor<'_, '_, '_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Resident {
            owner,
            control,
            work,
            ..
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.context() == context)
            .ok_or(Error::Gone)?;
        let root = control.installed_mut().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        let binding = original.binding();
        apply(&mut Editor::processor(
            binding,
            original.execution_binding().qualification(),
            root,
            work,
        ))
    }

    /// Join the primary owner's exact address selection, the Context Project
    /// holding and the Cell access on this processor. Reserved placements
    /// also retain the original Span authorization when one is present.
    ///
    /// # Safety
    /// The caller controls the trusted fixed-local environment. All code,
    /// stacks and handlers remain accessible; the target is ordinary coherent
    /// RAM and no independent user may race this native edit.
    pub unsafe fn project(
        &self,
        request: ProjectRequest,
        receiver: &'static crate::basis::cell::AccessPreparation,
        access: crate::basis::cell::AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        self.with_editor(request.context(), |editor| unsafe {
            editor.project(request, receiver, access, mode)
        })
    }

    /// Publish a recovery decision using this processor's installed CPU Context.
    ///
    /// # Safety
    /// The original processor and native mapping requirements of [Self::project] apply.
    pub unsafe fn publish_recovery(
        &self,
        context: ContextId,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static crate::basis::cell::AccessPreparation,
        permit: crate::basis::pend::HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        self.with_editor(context, |editor| unsafe {
            editor.publish_recovery(attempt, input, receiver, permit, mode)
        })
    }

    /// Admit one revision selected by the address owner. A fresh full Cell
    /// preparation is required for widening. The Protect operation is checked
    /// at admission; the original Project and Span grants remain continuous.
    pub fn begin_protect(
        &self,
        request: ProtectRequest,
        replacement: Option<(
            &'static crate::basis::cell::AccessPreparation,
            crate::basis::cell::AccessId,
        )>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.with_editor(request.context(), |editor| {
            editor.protect_selected(request, replacement, mode)
        })
    }

    /// Advance this processor's original leaf effect. On withdrawal the
    /// caller has stopped all users of the prior revision on this CPU.
    ///
    /// # Safety
    /// Maintain the same native continuity and stopped-user obligations as
    /// the primary owner's advance_projection.
    pub unsafe fn advance_projection(
        &self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        self.with_editor(id.context(), |editor| unsafe {
            editor.advance_projection(id, mode)
        })
    }

    pub fn execution_binding(&self, id: ContextId) -> Result<Binding, Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.context() == id)
            .ok_or(Error::Gone)?;
        let root = local.control.installed().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        Ok(original.execution_binding())
    }

    /// Drive one local step. Closing either gate returns the original tree
    /// only after any accepted install and subsequent withdrawal are settled.
    ///
    /// # Safety
    /// The trusted scheduler preserves the code, stacks, handlers, live data
    /// and page-table visibility required across both native switches. Only
    /// this processor uses the offered tree, through this resident slot.
    pub unsafe fn advance(&'static self, id: ContextId, mode: TurnMode) -> Result<Progress, Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Resident {
            owner,
            control,
            work,
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.context() == id)
            .ok_or(Error::Gone)?;
        if let Some(root) = control.installed_mut() {
            root.installed().ok_or(Error::Scope)?;
            let mut editor = Editor::processor(
                original.binding(),
                original.execution_binding().qualification(),
                root,
                work,
            );
            if editor.has_preparation() {
                editor.cancel_preparation(mode)?;
                return Ok(Progress::Pending);
            }
            let editing = editor.editing_projection();
            match original.gate(control, editing)? {
                Gate::DrainProjection(projection) => {
                    let root = control.installed_mut().expect("original installed control");
                    let mut editor = Editor::processor(
                        original.binding(),
                        original.execution_binding().qualification(),
                        root,
                        work,
                    );
                    unsafe { editor.advance_projection(projection, mode) }?;
                    return Ok(Progress::Pending);
                }
                Gate::Open => return Ok(Progress::Installed),
                Gate::Retained => return Ok(Progress::Pending),
                Gate::Closed => (),
            }
        } else {
            original.gate(control, None)?;
        }
        if unsafe { control.advance(mode) }? {
            original.return_tree(|| control.take_tree())?;
            *owner = None;
            return Ok(Progress::Returned);
        }
        Ok(Progress::Pending)
    }
}

#[cfg(feature = "verification")]
#[path = "../../../../tests/basis/nest/installation.rs"]
pub(crate) mod verification;

#[cfg(target_arch = "riscv64")]
impl ContextSlot {
    pub(crate) fn with_fault_usage(
        &self,
        context: ContextId,
        qualify: impl FnOnce(
            ContextRef,
            &crate::metal::memory::mmu::internal::Usage<'_, '_, CellPage>,
        ) -> Result<crate::basis::nest::recovery::fault::FaultTarget, Error>,
    ) -> Result<crate::basis::nest::recovery::fault::FaultTarget, Error> {
        self.with_editor(context, |editor| editor.with_fault_usage(qualify))
    }
}
