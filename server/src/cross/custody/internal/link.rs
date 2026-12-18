//! Original source positions own native residency, peer offers and tree returns.
use super::view::{Editor, Effects, Work};
use core::{cell::RefCell, num::NonZeroUsize, ptr};
use {
    crate::{
        basis::{
            cell::table::CellPage,
            nest::{
                DeckId, DeckPermit, Error, LinkId, Nest, NestStorage, Phase, PierId, PreparedSeat,
                ProjectRequest, ProtectRequest, Qualification, RecoveryAttempt, RecoveryInput,
                ViewId, ViewProgress,
            },
            unit::KernelBinding,
        },
        utils::{
            identity::treaty::{Generation, LocalPosition, Location},
            sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
        },
    },
    metal::memory::mmu::{
        internal::{Peer, PeerSlots, QualifiedRoot, usage::Control as NativeControl},
        table::TableId,
        treaty::{Context, LocalContext},
    },
};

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
// Each Peer is written once into an exclusively supplied permanent
// position. Reusing a registry entry requires a different Peer. The
// position's address, its original Deck and qualification identify the
// Link without retaining a second copy of that identity.
fn peer_link(deck: DeckId, qualification: &'static Qualification, peer: &'static Peer) -> LinkId {
    LinkId {
        deck,
        source: PierId {
            qualification: qualification.id(),
            slot: NonZeroUsize::new(ptr::from_ref(peer).addr()).expect("permanent peer slot"),
        },
        generation: Generation::FIRST,
    }
}

pub(super) struct SourceState {
    deck: DeckId,
    pub(super) residence: Residence,
    pub(super) peers: &'static mut [Option<&'static Peer>],
    pub(super) boot_words: Option<&'static metal::memory::mmu::internal::BootWords>,
}

impl SourceState {
    fn native(&self, admitting: bool) -> Result<Context, Error> {
        let native = match self.residence {
            Residence::Installed(native) => native,
            _ => return Err(Error::Scope),
        };
        if let Some((peer, native)) = self
            .peers
            .iter()
            .flatten()
            .find_map(|&peer| peer.native_here().map(|n| (peer, n)))
        {
            if admitting && peer.closing() {
                return Err(Error::Shut);
            }
            return Ok(native);
        }
        Ok(native)
    }
}

/// The permanent source slot uses its original Turn for generation and handoff.
/// No native material or return position is stored in the logical Nest.
pub struct Source {
    qualification: &'static Qualification,
    state: TurnLock<LocalPosition<Option<SourceState>>>,
}

/// A custody already identifies its Deck. Only its original source and
/// issuance must survive independently of that Deck.
pub(in crate::cross::custody) type SourcePosition = Binding<()>;

impl Source {
    pub const fn new(qualification: &'static Qualification) -> Self {
        Self {
            qualification,
            state: TurnLock::new(LocalPosition {
                generation: None,
                audience: (),
                state: None,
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
    pub(in crate::cross::custody) fn prepare(
        &'static self,
        held: &mut TurnAccess<'_>,
        logical: DeckId,
    ) -> Result<Binding, Error> {
        self.qualification.check_open(held)?;
        let slot = held.access(&self.state).expect("original source");
        if slot.state.is_some() {
            return Err(Error::Busy);
        }
        let generation = slot.next_generation().ok_or(Error::Exhausted)?;
        Ok(Binding::at(logical, self, generation))
    }
}

/// A retained actual execution source, paired with its exact logical relation.
/// It cannot be constructed from a Deck identifier or observation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Binding<D = DeckId> {
    logical: D,
    source: Location<Source>,
}

// A Unit has one original Seat. Keep only the sealed source position
// beside it. An arbitrary Deck or public LinkId cannot construct a Binding.
impl<Entry> KernelBinding<Entry, Binding<()>> {
    pub(crate) fn native(&self) -> Option<Binding> {
        self.retained_seat()
            .map(|(deck, position)| Binding::new(deck, *position))
    }
}

impl Binding {
    fn at(logical: DeckId, storage: &'static Source, generation: Generation) -> Self {
        Self {
            logical,
            source: Location {
                storage,
                generation,
            },
        }
    }
    pub(in crate::cross::custody) fn new(logical: DeckId, position: SourcePosition) -> Self {
        Self {
            logical,
            source: position.source,
        }
    }
    pub(in crate::cross::custody) fn position(self) -> SourcePosition {
        Binding {
            logical: (),
            source: self.source,
        }
    }

    /// Only the original prepared Seat can accept this source, in the
    /// same Turn as publication of the Unit.
    pub(crate) fn publish_seat<Entry>(
        self,
        held: &mut TurnAccess<'_>,
        prepared: PreparedSeat,
        unit: &mut KernelBinding<Entry, Binding<()>>,
    ) {
        assert_eq!(prepared.deck(), self.deck());
        unit.retain_seat(prepared.publish(held), self.position());
    }

    pub(crate) fn link(self) -> LinkId {
        LinkId {
            deck: self.deck(),
            generation: self.source.generation,
            source: PierId {
                qualification: self.qualification().id(),
                slot: NonZeroUsize::new(ptr::from_ref(self.source.storage).addr())
                    .expect("stable source"),
            },
        }
    }
    // Publish once after all fallible checks in the original joint Turn.
    // An occupied position always has an actual residence.
    pub(super) fn publish(self, held: &mut TurnAccess<'_>, residence: Residence) {
        let slot = held
            .access(&self.source.storage.state)
            .expect("original source");
        assert!(slot.state.is_none());
        slot.advance(
            self.source.generation,
            Some(SourceState {
                deck: self.deck(),
                residence,
                peers: &mut [],
                boot_words: None,
            }),
        );
    }
    fn current(
        self,
        slot: &mut LocalPosition<Option<SourceState>>,
    ) -> Result<&mut SourceState, Error> {
        if slot.generation != Some(self.source.generation) {
            return Err(Error::Gone);
        }
        slot.state
            .as_mut()
            .filter(|state| state.deck == self.deck())
            .ok_or(Error::Gone)
    }
    pub(super) fn state<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut SourceState, Error> {
        self.current(
            held.access(&self.source.storage.state)
                .expect("original source"),
        )
    }
    pub(in crate::cross::custody) fn install(self, held: &mut TurnAccess<'_>, native: Context) {
        self.publish(held, Residence::Installed(native));
    }
    pub(super) fn take(self, held: &mut TurnAccess<'_>) -> Residence {
        let slot = held
            .access(&self.source.storage.state)
            .expect("original source");
        let state = self
            .current(slot)
            .expect("original source generation and Deck");
        assert!(state.peers.iter().all(Option::is_none));
        slot.state.take().expect("occupied source").residence
    }
    pub(in crate::cross::custody) fn release(self, held: &mut TurnAccess<'_>) {
        assert!(matches!(self.take(held), Residence::Installed(_)));
    }
    pub(super) fn reap(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let logical = self.logical;
        let count = self.state(held)?.peers.len();
        for index in 0..count {
            if let Some(peer) = self.state(held)?.peers[index]
                && peer.returned()
            {
                let state = held.access(logical.state()).expect("Nest");
                let id = peer_link(logical, self.source.storage.qualification(), peer);
                let slot = state.link(id)?.0;
                state.detach_link(slot, id);
                self.state(held)?.peers[index] = None;
            }
        }
        Ok(())
    }
    pub(super) fn close_peers(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        for peer in self.state(held)?.peers.iter().flatten() {
            peer.close();
        }
        Ok(())
    }

    pub(super) fn publish_boot_words(
        self,
        page: metal::memory::mmu::internal::BootWords,
        slot: &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
        mode: TurnMode,
    ) -> Result<
        (),
        (
            &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::BootWords>,
            Error,
        ),
    > {
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        if let Err(error) = self.plan(&mut plan) {
            return Err((slot, error));
        }
        let mut supplied = Some(slot);
        match plan.acquire(mode, |held| {
            self.check_admission(held)?;
            let state = self.state(held)?;
            if state.boot_words.is_some() {
                return Err(Error::Busy);
            }
            state.boot_words = Some(supplied.take().expect("original slot").write(page));
            Ok(())
        }) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err((supplied.expect("unconsumed slot"), error)),
            Err(error) => Err((supplied.expect("unconsumed slot"), error.into())),
        }
    }

    pub(crate) fn deck(self) -> DeckId {
        self.logical
    }
    pub(crate) fn qualification(self) -> &'static Qualification {
        self.source.storage.qualification()
    }
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(self.logical.state())
            .map_err(|_| Error::Capacity)?;
        self.source.storage.plan(plan)
    }
    pub(crate) fn native_held(
        self,
        held: &mut TurnAccess<'_>,
        admitting: bool,
    ) -> Result<Context, Error> {
        self.state(held)?.native(admitting)
    }
    pub(crate) fn native(self) -> Result<Context, Error> {
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| self.native_held(held, false))?
    }
    // All three positions stay protected through the caller's decision.
    // Sample the stable gate before borrowing the other two together, but
    // report its refusal only after the exact logical and native identities.
    fn attached<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        accepts: impl FnOnce(&Nest) -> bool,
    ) -> Result<(&'a mut crate::basis::nest::State, &'a SourceState), Error> {
        let qualified = self.qualification().is_open(held);
        let (state, slot) = held
            .access_pair(self.logical.state(), &self.source.storage.state)
            .expect("original Nest and source");
        let source = {
            let (parent, phase, mut links) = state.retained_links(self.deck())?;
            let source = self.current(slot)?;
            let original = self.link();
            if !links.any(|id| id == original) {
                return Err(Error::Gone);
            }
            if phase != Phase::Living || !accepts(parent) || !qualified {
                return Err(Error::Shut);
            }
            source
        };
        Ok((state, source))
    }

    pub(crate) fn boot_words(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<&'static metal::memory::mmu::internal::BootWords>, Error> {
        Ok(self.state(held)?.boot_words)
    }

    pub(crate) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.attached(held, Nest::is_open).map(|_| ())
    }
    pub(crate) fn check_continuation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.attached(held, Nest::allows_continuation).map(|_| ())
    }

    pub(crate) fn check_admission(self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        self.current_held(held, Nest::is_open)
    }

    pub(crate) fn check_execution(self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        self.current_held(held, Nest::allows_continuation)
    }

    /// The exact published peer may be prepared before its hardware root
    /// is current. The original Source and Nest retain both associations.
    pub(crate) fn check_peer(self, held: &mut TurnAccess<'_>, peer: &Peer) -> Result<(), Error> {
        let (state, native) = self.attached(held, Nest::allows_continuation)?;
        if !matches!(native.residence, Residence::Installed(_))
            || !native
                .peers
                .iter()
                .flatten()
                .any(|&original| ptr::eq(original, peer))
        {
            return Err(Error::Scope);
        }
        if peer.closing() || peer.returned() {
            return Err(Error::Shut);
        }
        state.check_shared_dispatch(self.deck())
    }

    fn current_held(
        self,
        held: &mut TurnAccess<'_>,
        accepts: impl FnOnce(&Nest) -> bool,
    ) -> Result<Context, Error> {
        let (state, source) = self.attached(held, accepts)?;
        let Residence::Installed(native) = source.residence else {
            return Err(Error::Scope);
        };
        let fixed = native.root().is_none();
        if fixed && !state.nest(self.deck().nest())?.is_open() {
            return Err(Error::Shut);
        }
        let shared = source.peers.iter().flatten().any(|peer| !peer.returned());
        // Only these actual native paths require every retained view to be
        // stable before dispatch. Ordinary independent admission keeps its
        // original per-view checks and their error contract.
        if fixed || shared {
            state.check_shared_dispatch(self.deck())?;
        }
        let native = source.native(true)?;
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
impl Binding {
    pub(super) fn observe(self) -> Result<Use, Error> {
        self.source.storage.state.acquire(|slot| {
            Ok(match &self.current(slot)?.residence {
                Residence::Offered { processor, .. } => Use::Offered(*processor),
                Residence::Starting(p) => Use::Starting(*p),
                Residence::Installed(c) => Use::Installed(c.processor()),
                Residence::Withdrawing(p) => Use::Withdrawing(*p),
                Residence::Returned(_) => Use::Returned,
            })
        })?
    }
}

enum Gate {
    Open,
    Retained,
    DrainView(crate::basis::nest::ViewId),
    Closed,
}
impl Binding {
    fn claim(
        nest: &'static crate::basis::nest::NestStorage,
        id: DeckId,
        source: &'static Source,
        processor: usize,
        receive: impl FnOnce(Self, QualifiedRoot<CellPage>),
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(&nest.state).expect("Nest");
        source.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            source.qualification().check_open(held)?;
            // A caller supplies both arguments. Check the original position
            // before consulting a Deck, even if the generations coincide.
            if !ptr::eq(id.owner(), nest) {
                return Err(Error::Gone);
            }
            id.check_open(held)?;
            let slot = held.access(&source.state).expect("source");
            let original = Binding::at(id, source, slot.generation.ok_or(Error::Gone)?);
            let state = original.current(slot)?;
            if !matches!(state.residence, Residence::Offered{processor:p,..} if p==processor) {
                return Err(Error::Scope);
            }
            let state = held.access(id.state()).expect("Nest");
            state
                .deck(id)?
                .check_custody(crate::utils::identity::treaty::Slot::new(0).unwrap())?;
            let position = state.prepare_link()?;
            let Residence::Offered { tree, .. } = core::mem::replace(
                &mut original.state(held).expect("validated source").residence,
                Residence::Starting(processor),
            ) else {
                unreachable!()
            };
            receive(original, tree);
            held.access(id.state())
                .expect("Nest")
                .attach_link(position, original.link(), None);
            Ok(())
        })?
    }
    fn return_tree(self, control: &mut NativeControl<CellPage>) -> Result<(), Error> {
        let processor = control.processor().ok_or(Error::Scope)?;
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            let position = held.access(self.logical.state()).expect("Nest").link(self.link())?.0;
            let residence = &mut self.state(held)?.residence;
            if !matches!(residence, Residence::Starting(p) | Residence::Withdrawing(p) if *p == processor) {
                return Err(Error::State);
            }
            *residence = Residence::Returned(control.take_tree());
            held.access(self.logical.state()).expect("Nest").detach_link(position,self.link());
            Ok(())
        })?
    }

    fn begin_withdrawal(
        self,
        native: Context,
        control: &mut NativeControl<CellPage>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let logical = self.logical;
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_open(held)?;
            let source = self.state(held)?;
            if !matches!(source.residence, Residence::Installed(current) if current == native)
                || source.peers.iter().any(Option::is_some)
            {
                return Err(Error::Busy);
            }
            let id = self.deck();
            let state = held.access(logical.state()).expect("Nest");
            let current = state.deck(id)?;
            if current.has_units() || current.view_count() != 0 || state.has_deck_exclusions(id) {
                return Err(Error::Busy);
            }
            let Some(position) = state.sole_link(id, self.link())? else {
                return Err(Error::Busy);
            };
            state.close_link(position, self.link())?;
            self.state(held)?.residence = Residence::Withdrawing(native.processor());
            control.claim_step(false);
            Ok(())
        })?
    }

    fn gate(
        self,
        control: &mut NativeControl<CellPage>,
        editing: Option<crate::basis::nest::ViewId>,
    ) -> Result<Gate, Error> {
        let processor = control.processor().ok_or(Error::Scope)?;
        let installed = control
            .installed()
            .map(|root| {
                root.installed()
                    .map(|(_, current)| current)
                    .ok_or(Error::Scope)
            })
            .transpose()?;
        let logical = self.logical;
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            let open = self.qualification().is_open(held);
            let withdrawing = match self.state(held)?.residence {
                Residence::Withdrawing(p) if p == processor => true,
                Residence::Starting(p) if p == processor => false,
                Residence::Installed(native) if native.processor() == processor => false,
                _ => return Err(Error::Scope),
            };
            let state = held.access(logical.state()).expect("Nest");
            let parent = state.nest(logical.nest())?.phase;
            let phase = state.deck(self.deck())?.phase();
            if !withdrawing && open && parent == Phase::Living && phase == Phase::Living {
                self.state(held)?.residence = match installed {
                    Some(native) => Residence::Installed(native),
                    None => Residence::Starting(processor),
                };
                control.claim_step(true);
                return Ok(Gate::Open);
            }
            if installed.is_some() && state.deck(self.deck())?.has_units() {
                return Ok(Gate::Retained);
            }
            if let Some(id) = editing.or(state.deck_view_head(self.deck())?) {
                state.remove_view(id)?;
                return Ok(Gate::DrainView(id));
            }
            let position = state.link(self.link())?.0;
            state.close_link(position, self.link())?;
            self.state(held)?.residence = Residence::Withdrawing(processor);
            control.claim_step(false);
            Ok(Gate::Closed)
        })?
    }
}

/// Native walks and logical Links have the same capacity but separate
/// owners. A Peer can return between the logical reap and a native offer.
pub type SharedPeers<const N: usize> = [PeerSlots<N>; 2];

// Deck and qualification are checked once for the whole snapshot. Each
// entry keeps the exact source, its issuance and the observed close gate.
type ObservedLink = LocalPosition<bool, NonZeroUsize, Generation>;

/// Caller-owned scratch. Only the overwritten prefix is borrowed for
/// later comparison. Its contents can never issue a Link or a Peer.
pub type SharedAssociations = [Option<ObservedLink>];

fn shared_associations<'state>(
    state: &'state mut crate::basis::nest::State,
    deck: DeckId,
    qualification: &'static Qualification,
) -> Result<impl Iterator<Item = Result<ObservedLink, Error>> + 'state, Error> {
    Ok(state
        .deck_links(deck)?
        .map(move |(_, id, original, closing)| {
            if id.source().qualification() != qualification.id() || original.grant().is_some() {
                return Err(Error::Scope);
            }
            Ok(LocalPosition {
                audience: id.source().slot,
                generation: id.generation,
                state: closing,
            })
        }))
}

/// The exact shared-root membership observed before an offer is attempted.
#[must_use]
pub struct PreparedSharedOffer<'obs, const P: usize, const U: usize> {
    deck: DeckId,
    views: crate::basis::nest::view::DeckViews<P>,
    associations: &'obs SharedAssociations,
    members: crate::basis::nest::deck::seat::Seats<[Option<crate::basis::unit::UnitId>; U]>,
}

impl<const P: usize, const U: usize> PreparedSharedOffer<'_, P, U> {
    /// Prepaid workspace bound for independent view and access paths.
    /// Physical overlap can reduce the executor nodes used by the final plan.
    pub const fn turn_bound() -> Option<usize> {
        let Some(paths) = P.checked_mul(crate::basis::nest::view::ACTIVE_VIEW_TURNS) else {
            return None;
        };
        paths.checked_add(3)
    }
}

impl super::Custody<'_, '_> {
    /// Pair the native registry with the original Source's link positions.
    /// A failed preflight retains the supplied positions with their caller.
    pub fn supply_shared_peers<const N: usize>(
        &mut self,
        supply: &'static mut SharedPeers<N>,
    ) -> Result<(), (Error, &'static mut SharedPeers<N>)> {
        let binding = self.execution_binding();
        let mut space = TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        if let Err(error) = binding.plan(&mut plan) {
            return Err((error, supply));
        }
        let mut supply = Some(supply);
        let outcome = plan.acquire(TurnMode::Fast, |held| {
            binding.check_admission(held)?;
            let state = binding.state(held)?;
            if N == 0 || !state.peers.is_empty() || !self.payload.root.needs_peer_slots() {
                return Err(Error::Capacity);
            }
            let [native, logical] = supply.take().expect("original positions");
            self.payload
                .root
                .supply_peer_slots(native)
                .ok()
                .expect("qualified native position");
            state.peers = logical.into_positions();
            Ok(())
        });
        match outcome {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err((error, supply.expect("unchanged positions"))),
            Err(error) => Err((error.into(), supply.expect("unchanged positions"))),
        }
    }

    /// Capture the retained view, source and Unit membership for one offer.
    pub fn prepare_shared_offer<'obs, const P: usize, const U: usize>(
        &self,
        scratch: &'obs mut SharedAssociations,
    ) -> Result<PreparedSharedOffer<'obs, P, U>, Error> {
        let deck = self.deck();
        let qualification = self.qualification();
        let views = self.deck().deck_views::<P>(qualification)?;
        self.locator().state().acquire(|state| {
            let count = state.deck(deck)?.link_count();
            let snapshot = scratch.get_mut(..count).ok_or(Error::Capacity)?;
            {
                let mut associations = shared_associations(state, deck, qualification)?;
                for entry in &mut *snapshot {
                    *entry = Some(associations.next().ok_or(Error::Busy)??);
                }
                if associations.next().is_some() {
                    return Err(Error::Busy);
                }
            }
            Ok(PreparedSharedOffer {
                deck,
                views,
                associations: snapshot,
                members: state.shared_members::<U>(deck)?,
            })
        })?
    }

    /// Offer the installed tree to an additional CPU from the original supply.
    ///
    /// # Safety
    /// Qualify the peer for all trusted mappings, attributes and code in the
    /// original tree. Preserve every resident CPU working environment. The peer
    /// runs admitted Units only and can fence and stop independently. Quiesce
    /// users across native edits until the original revision commits.
    ///
    /// P and U are the caller's prepaid view and member bounds.
    /// TURNS must cover the full union of dependencies before any new offer.
    pub unsafe fn share_installed_deck<const P: usize, const U: usize, const TURNS: usize>(
        &mut self,
        offer: PreparedSharedOffer<'_, P, U>,
        processor: usize,
        slot: &'static mut core::mem::MaybeUninit<metal::memory::mmu::internal::Peer>,
    ) -> Result<&'static metal::memory::mmu::internal::Peer, Error> {
        // One Nest, one qualification, and the existing bounded recovery,
        // Cell and three continuous grant paths per stable view.
        let needed = PreparedSharedOffer::<P, U>::turn_bound().ok_or(Error::Capacity)?;
        if TURNS < needed {
            return Err(Error::Capacity);
        }
        let binding = self.locator();
        let deck = self.deck();
        let qualification = self.qualification();
        if offer.deck != deck || !ptr::eq(offer.views.qualification(), qualification) {
            return Err(Error::Scope);
        }
        let PreparedSharedOffer {
            views,
            associations: original_associations,
            members: original_members,
            ..
        } = offer;
        let mut space = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { [const { None }; crate::basis::nest::view::ACTIVE_VIEW_PINS] }; P];
        let mut plan = space.plan_with_pins(pins.as_flattened_mut());
        let original = self.execution_binding();
        original.plan(&mut plan)?;
        views.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            views.refresh_for_shared_root(self.deck(), held)?;
            let state = held.access(binding.state()).expect("original Nest");
            if state.nest(binding.id())?.phase != Phase::Living {
                return Err(Error::Shut);
            }
            if state.deck(deck)?.link_count() != original_associations.len() {
                return Err(Error::Busy);
            }
            {
                let mut actual = shared_associations(state, deck, qualification)?;
                for original in original_associations {
                    if Some(actual.next().ok_or(Error::Busy)??) != *original {
                        return Err(Error::Busy);
                    }
                }
                if actual.next().is_some() {
                    return Err(Error::Busy);
                }
            }
            if state.shared_members::<U>(deck)? != original_members {
                return Err(Error::Busy);
            }
            original.reap(held)?;
            let state = held.access(binding.state()).expect("Nest");
            let association_slot = state.prepare_link()?;
            if state.deck(self.deck())?.phase() != Phase::Living {
                return Err(Error::Shut);
            }
            let (index, peer) = self
                .payload
                .root
                .share(processor, slot)
                .map_err(Error::Switch)?;
            let id = peer_link(deck, qualification, peer);
            let returned =
                original.state(held).expect("validated source").peers[index].replace(peer);
            let state = held.access(binding.state()).expect("Nest");
            state.attach_link(association_slot, id, None);
            if let Some(original) = returned {
                // The original peer may return between the reap and the native offer.
                let prior = peer_link(deck, qualification, original);
                let position = state.link(prior).expect("original returned peer").0;
                state.detach_link(position, prior);
            }
            Ok(peer)
        })?
    }
}

type Control = &'static mut LocalContext<'static>;

pub use super::super::InstallationProgress as Progress;

struct Resident {
    control: NativeControl<CellPage>,
    owner: Option<Binding>,
    work: Work,
}

/// Prepaid processor-local storage. The scheduler retains this static slot,
/// including the control during unconfirmed writes, independently of a Unit.
/// RefCell and the native control keep it local to the original processor.
pub struct DeckSlot {
    resident: RefCell<Resident>,
}

impl DeckSlot {
    pub fn new<const E: usize>(control: Control, effects: &'static mut Effects<E>) -> Self {
        Self::from_control(NativeControl::new(control), effects)
    }

    /// Retain an admitted MMU control with its provider-specific preparation.
    pub fn from_control<const E: usize>(
        control: NativeControl<CellPage>,
        effects: &'static mut Effects<E>,
    ) -> Self {
        Self {
            resident: RefCell::new(Resident {
                control,
                owner: None,
                work: effects.bind(),
            }),
        }
    }

    /// Receive an offered frozen tree into the resident slot. No native write
    /// is attempted here. The caller must own the original processor control.
    pub fn claim(
        &'static self,
        nest: &'static NestStorage,
        id: DeckId,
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
        Binding::claim(nest, id, source, processor, |original, tree| {
            local.control.receive(tree);
            local.owner = Some(original);
        })
    }

    pub(crate) fn observe_root(&self, id: DeckId) -> Result<(Phase, Option<TableId>), Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.deck() == id)
            .ok_or(Error::Gone)?;
        original.logical.state().acquire(|state| {
            state.link(original.link())?;
            Ok((state.deck(id)?.phase(), local.control.root_id()))
        })?
    }

    pub fn observe_deck(&self, id: DeckId) -> Result<super::super::RootObservation, Error> {
        let (phase, root) = self.observe_root(id)?;
        Ok(super::super::RootObservation { phase, root })
    }

    fn with_editor<R>(
        &self,
        deck: DeckId,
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
            .filter(|original| original.deck() == deck)
            .ok_or(Error::Gone)?;
        let root = control.installed_mut().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        let binding = original.logical;
        apply(&mut Editor::processor(
            binding,
            original.qualification(),
            root,
            work,
        ))
    }

    /// Join the primary owner's exact address selection, the Deck Project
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
        receiver: &'static crate::basis::cell::UseReceiver,
        access: crate::basis::cell::UseId,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        self.with_editor(request.deck(), |editor| unsafe {
            editor.project(request, receiver, access, mode)
        })
    }

    /// Publish a recovery decision using this processor's installed CPU Context.
    ///
    /// # Safety
    /// The original processor and native mapping requirements of [Self::project] apply.
    pub unsafe fn publish_recovery(
        &self,
        deck: DeckId,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static crate::basis::cell::UseReceiver,
        permit: crate::basis::pend::HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<ViewId, Error> {
        self.with_editor(deck, |editor| unsafe {
            editor.publish_recovery(attempt, input, receiver, permit, mode)
        })
    }

    /// Appoint a User recovery source on the original installed Deck of
    /// this local CPU owner.
    ///
    /// # Safety
    /// The trusted owner authorizes User access to recoverable contents on
    /// this exact Deck subject to the supplied authority and rights.
    pub unsafe fn reserve_user_recoverable_span(
        &self,
        deck: DeckId,
        range: limen_treaty::model::NestRange,
        grant: crate::basis::pend::HoldingAccess<crate::basis::nest::NestReserve>,
        window: &crate::basis::flat::RecoveryWindow,
        ceiling: crate::basis::cell::Rights,
        mode: TurnMode,
    ) -> Result<crate::basis::nest::SpanId, Error> {
        self.with_editor(deck, |editor| {
            super::ReserveIssuer::new(editor.binding, editor.root, editor.qualification)
                .reserve_user_recovery(range, grant, window, ceiling, mode)
        })
    }

    /// Admit one revision selected by the address owner. A fresh full Cell
    /// preparation is required for widening. The Protect operation is checked
    /// at admission; the original Project and Span grants remain continuous.
    pub fn begin_protect(
        &self,
        request: ProtectRequest,
        replacement: Option<(
            &'static crate::basis::cell::UseReceiver,
            crate::basis::cell::UseId,
        )>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.with_editor(request.deck(), |editor| {
            editor.protect_selected(request, replacement, mode)
        })
    }

    /// Advance this processor's original leaf effect. On withdrawal the
    /// caller has stopped all users of the prior revision on this CPU.
    ///
    /// # Safety
    /// Maintain the same native continuity and stopped-user obligations as
    /// the primary owner's advance_view.
    pub unsafe fn advance_view(&self, id: ViewId, mode: TurnMode) -> Result<ViewProgress, Error> {
        self.with_editor(id.deck(), |editor| unsafe { editor.advance_view(id, mode) })
    }

    pub fn execution_binding(&self, id: DeckId) -> Result<Binding, Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.deck() == id)
            .ok_or(Error::Gone)?;
        let root = local.control.installed().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        Ok(*original)
    }

    /// Appoint the original, installed Deck's two fixed User buffers once.
    /// Rejection returns the empty slot without replacing an existing pair.
    ///
    /// # Safety
    /// Keep both translations fixed and their ordinary RAM exclusively owned
    /// until all Users and native uses have left. Exclude conflicting aliases.
    pub unsafe fn appoint_boot_buffers<const N: usize, const O: usize>(
        &self,
        id: DeckId,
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
        let binding = match self.execution_binding(id) {
            Ok(binding) => binding,
            Err(error) => return Err((slot, error)),
        };
        let mut local = match self.resident.try_borrow_mut() {
            Ok(local) => local,
            Err(_) => return Err((slot, Error::Busy)),
        };
        let Some(root) = local.control.installed_mut() else {
            return Err((slot, Error::State));
        };
        let page = match unsafe { root.boot_buffers::<N, O>(input, output, mode) } {
            Ok(page) => page,
            Err(error) => return Err((slot, Error::Table(error))),
        };
        binding.publish_boot_words(page, slot, mode)
    }

    /// Close this quiescent local use without closing its logical Deck.
    /// The original processor still owes its actual native withdrawal.
    /// Advance this same slot until the original root is returned.
    pub fn begin_withdrawal(&self, id: DeckId, mode: TurnMode) -> Result<(), Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Resident {
            owner,
            control,
            work,
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.deck() == id)
            .ok_or(Error::Gone)?;
        let root = control.installed().ok_or(Error::Busy)?;
        if work.has_preparation()
            || work.is_editing()
            || root.has_pending_edit()
            || root.has_translations()
            || root.has_live_peer()
        {
            return Err(Error::Busy);
        }
        let (_, native) = root.installed().ok_or(Error::Scope)?;
        original.begin_withdrawal(native, control, mode)
    }

    /// Drive one local step. Closing either gate returns the original tree
    /// only after any accepted install and subsequent withdrawal are settled.
    ///
    /// # Safety
    /// The trusted scheduler preserves the code, stacks, handlers, live data
    /// and page-table visibility required across both native switches. Only
    /// this processor uses the offered tree, through this resident slot.
    pub unsafe fn advance(&'static self, id: DeckId, mode: TurnMode) -> Result<Progress, Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Resident {
            owner,
            control,
            work,
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.deck() == id)
            .ok_or(Error::Gone)?;
        if let Some(root) = control.installed_mut() {
            root.installed().ok_or(Error::Scope)?;
            let mut editor =
                Editor::processor(original.logical, original.qualification(), root, work);
            if editor.has_preparation() {
                editor.cancel_preparation(mode)?;
                return Ok(Progress::Pending);
            }
            let editing = editor.editing_view();
            match original.gate(control, editing)? {
                Gate::DrainView(view) => {
                    let root = control.installed_mut().expect("original installed control");
                    let mut editor =
                        Editor::processor(original.logical, original.qualification(), root, work);
                    unsafe { editor.advance_view(view, mode) }?;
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
            original.return_tree(control)?;
            *owner = None;
            return Ok(Progress::Returned);
        }
        Ok(Progress::Pending)
    }
}

#[cfg(test)]
#[path = "../../../../tests/cross/custody/source.rs"]
mod tests;

native_fixture! {
    #[path = "../../../../tests/basis/nest/installation.rs"]
    pub(crate) mod verification;
}

impl DeckSlot {
    pub(crate) fn with_fault_usage(
        &self,
        deck: DeckId,
        qualify: impl FnOnce(
            DeckId,
            &metal::memory::mmu::internal::Usage<'_, '_, CellPage>,
        ) -> Result<crate::basis::nest::recovery::fault::FaultTarget, Error>,
    ) -> Result<crate::basis::nest::recovery::fault::FaultTarget, Error> {
        self.with_editor(deck, |editor| editor.with_fault_usage(qualify))
    }
}
