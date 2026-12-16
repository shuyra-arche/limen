//! Two live Nests occupy the same virtual address with different ordinary Cells.
#[path = "../../../../../../basis/nest/retirement_owner.rs"]
mod retirement_owner;
use super::*;
use limen_server::basis::nest::{DeckClose, DeckPublication, ViewStorage};
use limen_server::basis::{
    cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published},
    cell::{
        CellId, CellObject, CellPermit, CellReturn, Rights, UseReceiver, UseRequest, UseStorage,
    },
    nest::{Placement, ViewId, ViewProgress},
    pend::HoldingAccess,
};
use limen_server::cross::custody::internal::{Custody, SharedAssociations, SharedPeers};
use limen_server::utils::sync::treaty::TurnLock;
use metal::model::{ByteOffset, ByteRange};

#[path = "../../../../../../basis/ordinary_ram/shared.rs"]
mod ordinary_ram;

const ADDRESS: u64 = ALIAS + PAGE;
const MAJOR_WORD: u64 = 0xabc0_0171;
const PEER_WORD: u64 = 0xdef0_0282;

struct Data {
    home: CageStorage,
    object: ObjectSlot<CellObject>,
    returning: CellReturn,
    physical: HoldingSlot<CellPermit>,
    allocation: AllocationConstruction,
    spend: InitialSpend,
    input: UseReceiver,
}

struct PublishedData {
    home: CageOwner,
    object: Published<CellObject>,
    cell: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
    supply: &'static PendPool<CellPermit>,
}

impl Data {
    const fn new() -> Self {
        Self {
            home: CageStorage::new(),
            object: ObjectSlot::new(),
            returning: CellReturn::new(),
            physical: HoldingSlot::new(),
            allocation: AllocationConstruction::new(),
            spend: InitialSpend::for_cells(),
            input: UseReceiver::new(),
        }
    }

    #[inline(never)]
    fn publish<const N: usize>(
        &'static self,
        tree: &Tree<'_>,
        slot: &'static mut MaybeUninit<CellStorage>,
        accesses: &'static mut UseStorage<N>,
        start: u64,
        supply: &'static PendPool<CellPermit>,
    ) -> PublishedData {
        let slot = slot.write(CellStorage::for_general(accesses).unwrap());
        let physical = extent(start, start + PAGE);
        let home = self.home.create().unwrap();
        let (object, cell, allocation) = unsafe {
            ordinary_ram::publish_shared(
                tree.allowance,
                physical,
                mapped,
                slot,
                &self.spend,
                &self.allocation,
                &home,
                &self.object,
                &self.returning,
                None,
            )
        };
        PublishedData {
            home,
            object,
            cell,
            allocation,
            physical,
            supply,
        }
    }

    fn grant(
        &'static self,
        owner: &Custody<'_, '_>,
        data: &PublishedData,
    ) -> HoldingAccess<CellPermit> {
        let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
        data.object
            .issue_access(
                RootSupply::new(data.supply, &self.physical),
                bytes,
                UseRequest::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                Fast,
            )
            .unwrap()
            .0
    }

    fn map(
        &'static self,
        owner: &mut Custody<'_, '_>,
        cell: CellId,
        authority: HoldingAccess<CellPermit>,
        address: u64,
    ) -> ViewId {
        let id = self.stage_map(owner, authority, address);
        assert_eq!(
            unsafe { owner.advance_view(id, Fast) },
            Ok(ViewProgress::Active)
        );
        let observed = owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(
                InternalAddress::new(address),
            ))
            .unwrap()
            .unwrap();
        assert_eq!(observed.id, id.memo());
        assert_eq!(observed.target.cell, cell);
        assert_eq!(
            observed.target.bytes,
            ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap(),
        );
        id
    }

    fn stage_map(
        &'static self,
        owner: &mut Custody<'_, '_>,
        authority: HoldingAccess<CellPermit>,
        address: u64,
    ) -> ViewId {
        let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
        let input = self
            .input
            .prepare(
                authority,
                bytes,
                UseRequest::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                Fast,
            )
            .unwrap();
        let address = InternalAddress::new(address);
        unsafe { owner.map(Placement::Standalone, address, &self.input, input, Fast) }.unwrap()
    }

    #[inline(never)]
    fn refund(&'static self, data: PublishedData, authority: HoldingAccess<CellPermit>) {
        authority.release().unwrap();
        cell_access::root(data.supply, &data.object, authority.pend_id())
            .reclaim(Fast)
            .unwrap();
        data.object.revoke(Fast).unwrap();
        assert!((0..16).any(|_| data.object.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = self.object.returned().unwrap().unwrap();
        let custody = returned.take().unwrap();
        assert_eq!(custody.id(), data.cell);
        custody.release(Fast).ok().unwrap();
        returned.retire(Fast).unwrap();
        data.home.begin_close().unwrap();
        assert!((0..16).any(|_| data.home.advance_close(Fast).unwrap() == CloseProgress::Retired));
        assert_eq!(self.returning.observe(), Ok(Some(data.cell)));
        let mut material = None;
        unsafe { self.returning.retire(data.cell, &mut material, Fast) }.unwrap();
        let mut receipt = None;
        unsafe { material.unwrap().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        let original = receipt.finish(Fast).unwrap();
        assert_eq!(original.allocation, data.allocation);
        assert_eq!(original.physical, data.physical);
        receipt.acknowledge().unwrap();
    }
}

static MAJOR: Data = Data::new();
static PEER: Data = Data::new();

pub(super) struct Peer {
    data: PublishedData,
    major: ViewId,
}

// The peer owns this publication and its Context-specific grant between
// DistinctMap and DistinctClose. The major receives them only after the
// native close command has completed, for the original allocation refund.
static PEER_DATA: TurnLock<Option<(PublishedData, HoldingAccess<CellPermit>)>> =
    TurnLock::new(None);

fn unmap(owner: &mut Custody<'_, '_>, id: ViewId) {
    owner.nest().begin_unmap(id.memo()).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(id, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(
                InternalAddress::new(ADDRESS)
            )),
        Ok(None)
    );
}

// Only the original peer dispatcher accesses these positions. Each command
// returns to the dispatcher before the major sends the next one.
static mut CONTROL: MaybeUninit<metal::memory::mmu::treaty::LocalContext<'static>> =
    MaybeUninit::uninit();
static mut OWNER: MaybeUninit<Custody<'static, 'static>> = MaybeUninit::uninit();

static mut PEER_NEST: MaybeUninit<NestStorage> = MaybeUninit::uninit();

pub(super) struct Domain {
    nest: &'static NestStorage,
    id: nest::NestId,
    management: pend::HoldingAccess<nest::NestManagement>,
    object: Published<nest::NestOwner>,
    supply: &'static PendPool<nest::NestManagement>,
    context_supply: &'static PendPool<nest::DeckPermit>,
}

#[inline(never)]
pub(super) fn check_empty_domain(
    supply: &'static PendPool<nest::NestManagement>,
    context_supply: &'static PendPool<nest::DeckPermit>,
) -> Domain {
    static mut SPANS: SpanStorage<1> = SpanStorage::new();
    static mut MAPPINGS: MemoStorage<3> = MemoStorage::new();
    static mut PROJECTIONS: ViewStorage<3> = ViewStorage::new();
    static mut CONTEXTS: DeckStorage<3> = DeckStorage::new();
    static HOME: CageStorage = CageStorage::new();
    static mut ROOTS: limen_server::basis::cage::ObjectRoots<5> =
        limen_server::basis::cage::ObjectRoots::new();
    // These positions are lent once, exclusively to the stable Nest close receiver.
    static CLOSE: nest::NestClose = nest::NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    static MANAGEMENT: HoldingSlot<nest::NestManagement> = HoldingSlot::new();
    static NEXT: HoldingSlot<nest::NestManagement> = HoldingSlot::new();
    static CONTROLS: [HoldingSlot<nest::DeckPermit>; 4] = [const { HoldingSlot::new() }; 4];
    static CONTEXT_CLOSES: [DeckClose; 4] = [const { DeckClose::new() }; 4];
    static mut ASSOCIATIONS: limen_server::basis::nest::LinkStorage<3> =
        limen_server::basis::nest::LinkStorage::new();
    let nest = unsafe {
        (&mut *(&raw mut PEER_NEST)).write(
            NestStorage::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPPINGS),
                &mut *(&raw mut PROJECTIONS),
                &mut *(&raw mut CONTEXTS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        )
    };
    let window = InternalAddress::new(ADDRESS)
        .range(metal::model::ByteLength::new(3 * PAGE))
        .unwrap();
    // An empty logical domain need not satisfy a CPU leaf geometry.
    let domain = limen_treaty::model::NestAddress::new(ADDRESS + 1)
        .range(limen_treaty::model::ByteLength::new(3 * PAGE - 2))
        .unwrap();
    let home = HOME.create().unwrap();
    let nest::NestPublication {
        locator,
        management: grant,
        object,
        ..
    } = nest
        .publish_empty(
            home.directory(),
            domain,
            RootSupply::new(supply, &MANAGEMENT),
            &CLOSE,
            Fast,
        )
        .unwrap();
    let id = locator.id();
    assert_eq!(nest.locate(id).observe().unwrap().domain, Some(domain));
    let ids = [0, 1, 2].map(|i| {
        let (context, admin, _) = nest
            .create_empty_deck(
                grant,
                DeckPublication::new(
                    RootSupply::new(context_supply, &CONTROLS[i]),
                    &CONTEXT_CLOSES[i],
                ),
                Fast,
            )
            .unwrap();
        assert_eq!(nest.inspect_deck(admin, Fast).unwrap().custody, None);
        assert_eq!(nest.observe_rootless(context).unwrap().root, None);
        (context, admin)
    });
    assert!(matches!(
        nest.create_empty_deck(
            grant,
            DeckPublication::new(
                RootSupply::new(context_supply, &CONTROLS[3]),
                &CONTEXT_CLOSES[3]
            ),
            Fast
        ),
        Err(nest::Error::Capacity)
    ));
    nest.close_deck_authorized(ids[0].1, Fast).unwrap();
    nest.retire_empty_deck(ids[0].0).unwrap();
    let (reused, admin, _) = nest
        .create_empty_deck(
            grant,
            DeckPublication::new(
                RootSupply::new(context_supply, &CONTROLS[3]),
                &CONTEXT_CLOSES[3],
            ),
            Fast,
        )
        .unwrap();
    assert_ne!(reused, ids[0].0);
    assert_eq!(nest.inspect_deck(ids[0].1, Fast), Err(nest::Error::Gone));
    assert!(nest.inspect_deck(ids[1].1, Fast).is_ok());
    grant.release().unwrap();
    assert_eq!(CLOSE.original(), Ok(Some(id)));
    let (custody, returned) = retirement_owner::detach(&object, &CLOSE);
    assert_eq!(custody.acknowledge(Fast), Err(nest::Error::Busy));
    custody.shut(Fast).unwrap();
    for _ in 0..4 {
        if nest.locate(id).advance_retirement().unwrap() == nest::Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.locate(id).observe(), Err(nest::Error::Gone));
    assert_eq!(nest.observe_deck(reused), Err(nest::Error::Gone));
    admin.release().unwrap();
    retirement_owner::root(admin.pend_id(), |cursor| {
        returned.discover_root(context_supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    for (_, admin) in ids {
        admin.release().unwrap();
        retirement_owner::root(admin.pend_id(), |cursor| {
            returned.discover_root(context_supply, cursor, 64)
        })
        .reclaim(Fast)
        .unwrap();
    }
    assert!(matches!(
        nest.publish_empty(
            home.directory(),
            limen_server::basis::nest::logical_range(window),
            RootSupply::new(supply, &NEXT),
            &CLOSE,
            Fast,
        ),
        Err(nest::Error::Busy)
    ));
    custody.acknowledge(Fast).unwrap();
    retirement_owner::root(grant.pend_id(), |cursor| {
        returned.discover_root(supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
    returned.retire(Fast).unwrap();
    let nest::NestPublication {
        locator,
        management,
        object,
        ..
    } = nest
        .publish_empty(
            home.directory(),
            limen_server::basis::nest::logical_range(window),
            RootSupply::new(supply, &NEXT),
            &CLOSE,
            Fast,
        )
        .unwrap();
    let next = locator.id();
    assert_ne!(next, id);
    assert_eq!(custody.shut(Fast), Err(nest::Error::Gone));
    Domain {
        nest,
        id: next,
        management,
        object,
        supply,
        context_supply,
    }
}

pub(super) fn start(
    root: QualifiedRoot<CellPage>,
    firmware: core::ops::Range<usize>,
    domain: Domain,
) {
    use metal::{description::treaty::devicetree::DeviceTree, processor::treaty::RiscvCpus};
    let Domain {
        nest,
        id: next,
        management,
        object,
        supply,
        context_supply,
    } = domain;
    // Both working trees map the firmware bytes throughout this handshake.
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let cpu = cpus.cpu(smp::peer() as u64).unwrap();
    let mmu = RiscvMmu::describe(&cpu).unwrap().unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    let control = unsafe { (&mut *(&raw mut CONTROL)).write(admit_context(mmu).unwrap()) };
    let mut bound = unsafe { root.bind(control, Fast) }.ok().unwrap();
    unsafe { bound.install() }.unwrap();
    static OCCUPIED: HoldingSlot<limen_server::basis::nest::DeckPermit> = HoldingSlot::new();
    static OCCUPIED_CLOSE: DeckClose = DeckClose::new();
    static INITIAL: HoldingSlot<limen_server::basis::nest::DeckPermit> = HoldingSlot::new();
    static INITIAL_CLOSE: DeckClose = DeckClose::new();
    let (empty, existing, _) = nest
        .create_empty_deck(
            management,
            DeckPublication::new(RootSupply::new(context_supply, &OCCUPIED), &OCCUPIED_CLOSE),
            Fast,
        )
        .unwrap();
    static QUALIFICATION: nest::Qualification = nest::Qualification::new();
    static PROCESSOR_SOURCE: limen_server::cross::custody::internal::Source =
        limen_server::cross::custody::internal::Source::new(&QUALIFICATION);
    let installed = Context::current();
    let domain = nest.locate(next).observe().unwrap();
    static mut EFFECTS: limen_server::cross::custody::internal::Effects<3> =
        limen_server::cross::custody::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    static CLOSED_QUALIFICATION: nest::Qualification = nest::Qualification::new();
    static CLOSED_SOURCE: limen_server::cross::custody::internal::Source =
        limen_server::cross::custody::internal::Source::new(&CLOSED_QUALIFICATION);
    CLOSED_QUALIFICATION.close().unwrap();
    // Reuse one rejected material position on the peer's resident dispatcher.
    // Each failure must leave both the installed tree and its effect supply intact.
    let (mut bound, mut effects) = (bound, effects);
    for (source, receiver, close, expected) in [
        (
            &PROCESSOR_SOURCE,
            &OCCUPIED,
            &INITIAL_CLOSE,
            nest::Error::Pend(pend::Error::Installed),
        ),
        (
            &PROCESSOR_SOURCE,
            &INITIAL,
            &OCCUPIED_CLOSE,
            nest::Error::Busy,
        ),
        (&CLOSED_SOURCE, &INITIAL, &INITIAL_CLOSE, nest::Error::Shut),
    ] {
        let failure = nest
            .attach_local_root(
                management,
                bound,
                effects,
                source,
                DeckPublication::new(RootSupply::new(context_supply, receiver), close),
                Fast,
            )
            .err()
            .expect("reject conflicting adoption");
        (bound, effects) = (failure.0, failure.1);
        assert_eq!(failure.2, expected);
        assert_eq!(Context::current(), installed);
        assert_eq!(nest.locate(next).observe(), Ok(domain));
        assert_eq!(INITIAL_CLOSE.original(), Ok(None));
    }
    existing.release().unwrap();
    assert_eq!(
        OCCUPIED_CLOSE.acknowledge(nest, empty, Fast),
        Err(nest::Error::Busy)
    );
    OCCUPIED_CLOSE.shut(nest, empty, Fast).unwrap();
    nest.retire_empty_deck(empty).unwrap();
    OCCUPIED_CLOSE.acknowledge(nest, empty, Fast).unwrap();
    assert_eq!(
        OCCUPIED_CLOSE.shut(nest, empty, Fast),
        Err(nest::Error::Gone)
    );

    let (owner, initial, _) = nest
        .attach_local_root(
            management,
            bound,
            effects,
            &PROCESSOR_SOURCE,
            DeckPublication::new(RootSupply::new(context_supply, &INITIAL), &INITIAL_CLOSE),
            Fast,
        )
        .ok()
        .unwrap();
    assert_eq!(
        nest.inspect_deck(initial, Fast),
        nest.observe_deck(owner.deck())
    );
    assert_eq!(INITIAL_CLOSE.original(), Ok(Some(owner.deck())));
    let owner = unsafe { (&mut *(&raw mut OWNER)).write(owner) };
    assert_eq!(owner.id(), next);
    assert!(owner.observe_deck(owner.deck()).unwrap().root.is_some());
    let outside = InternalAddress::new(ADDRESS + 3 * PAGE)
        .range(metal::model::ByteLength::new(PAGE))
        .unwrap();
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(outside)),
        Err(nest::Error::Scope)
    );
    initial.release().unwrap();
    context_authority::settle(nest, next, context_supply);
    management.release().unwrap();
    retirement_owner::root(management.pend_id(), |cursor| {
        object.discover_root(supply, cursor, 64)
    })
    .reclaim(Fast)
    .unwrap();
}

pub(super) fn map_peer(test: Peer) {
    let owner = unsafe { (&mut *(&raw mut OWNER)).assume_init_mut() };
    assert_ne!(owner.id(), test.major.memo().nest());
    let authority = PEER.grant(owner, &test.data);
    let ids = [0, 1, 2].map(|i| PEER.map(owner, test.data.cell, authority, ADDRESS + i * PAGE));
    for (i, id) in ids.iter().enumerate() {
        let at = InternalAddress::new(ADDRESS + i as u64 * PAGE);
        assert_eq!(
            owner
                .nest()
                .locate(owner.id())
                .memo_at(limen_server::basis::nest::logical_address(at))
                .unwrap()
                .unwrap()
                .id,
            id.memo()
        );
        assert_eq!(owner.nest().memo_view_counts(id.memo()), Ok((1, 1)));
    }
    for id in [ids[1], ids[2]] {
        owner.nest().begin_unmap(id.memo()).unwrap();
        assert_eq!(
            unsafe { owner.advance_view(id, Fast) },
            Ok(ViewProgress::Removed)
        );
    }
    assert_eq!(
        owner.nest().observe_memo(test.major.memo()),
        Err(nest::Error::Gone)
    );
    assert!(matches!(
        owner.nest().next_memo_view(test.major.memo(), None),
        Err(nest::Error::Gone)
    ));
    let word = ADDRESS as *mut u64;
    assert_eq!(unsafe { word.read_volatile() }, 0);
    unsafe { word.write_volatile(PEER_WORD) };
    PEER_DATA
        .acquire(|slot| assert!(slot.replace((test.data, authority)).is_none()))
        .unwrap();
}

pub(super) fn close(reserve_supply: &'static PendPool<NestReserve>) {
    let owner = unsafe { (&mut *(&raw mut OWNER)).assume_init_mut() };
    let (data, authority) = PEER_DATA.acquire(Option::take).unwrap().unwrap();
    assert_eq!(
        unsafe { (ADDRESS as *const u64).read_volatile() },
        PEER_WORD
    );
    let mapping = owner
        .nest()
        .locate(owner.id())
        .memo_at(limen_server::basis::nest::logical_address(
            InternalAddress::new(ADDRESS),
        ))
        .unwrap()
        .unwrap();
    let original = owner.deck();
    let nest = unsafe { (&*(&raw const PEER_NEST)).assume_init_ref() };
    static mut OFFER: MaybeUninit<metal::memory::mmu::internal::Peer> = MaybeUninit::uninit();
    let processor = usize::from(smp::peer() == 0);
    static mut PEERS: SharedPeers<1> = SharedPeers::new();
    owner
        .supply_shared_peers(unsafe { &mut *(&raw mut PEERS) })
        .map_err(|(error, _)| error)
        .unwrap();
    let mut associations = SharedAssociations::<2>::new();
    let offered = unsafe {
        owner.share_installed_deck::<3, 2, { PreparedSharedOffer::<3, 2>::turn_bound().unwrap() }>(
            owner
                .prepare_shared_offer::<3, 2, _>(&mut associations)
                .unwrap(),
            processor,
            &mut *(&raw mut OFFER),
        )
    }
    .unwrap();
    // There is a vacant logical Link and another real fixture Hart, but
    // the installed root only paid for one additional native position.
    static mut EXCESS: MaybeUninit<metal::memory::mmu::internal::Peer> = MaybeUninit::uninit();
    let next = (0..(SHARE_PEERS + 1))
        .find(|id| *id != processor && *id != smp::peer())
        .unwrap();
    assert!(matches!(
        unsafe {
            owner.share_installed_deck::<3, 2, { PreparedSharedOffer::<3, 2>::turn_bound().unwrap() }>(
                owner.prepare_shared_offer::<3, 2, _>(&mut associations).unwrap(),
                next,
                &mut *(&raw mut EXCESS),
            )
        },
        Err(nest::Error::Switch(
            metal::memory::mmu::treaty::SwitchError::Scope
        ))
    ));
    assert!(!offered.returned());
    let active = nest.deck_view(original).unwrap().unwrap();
    assert_eq!(mapping.target.cell, data.cell);
    let cold = PEER.stage_map(owner, authority, ADDRESS + 2 * PAGE);
    let pending = PEER.stage_map(owner, authority, ADDRESS + PAGE);
    assert_eq!(
        unsafe { owner.advance_view(pending, Fast) },
        Ok(ViewProgress::Pending)
    );
    static QUALIFIED_RESERVE: HoldingSlot<NestReserve> = HoldingSlot::new();
    owner.qualification().close().unwrap();
    assert_eq!(
        nest.locate(owner.id()).observe().unwrap().phase,
        nest::Phase::Living
    );
    assert_eq!(
        nest.observe_deck(original).unwrap().phase,
        nest::Phase::Living
    );
    assert!(matches!(
        owner.reserve_issuer().issue_reserve(
            RootSupply::new(reserve_supply, &QUALIFIED_RESERVE),
            mapping.range,
            Fast,
        ),
        Err(nest::Error::Shut)
    ));
    assert_eq!(
        unsafe { owner.advance_view(pending, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        owner.nest().observe_view(pending).unwrap().phase,
        nest::ViewPhase::Removing
    );
    offered.close();
    assert!(offered.returned());
    for id in [pending, cold, active] {
        assert_eq!(
            unsafe { owner.advance_view(id, Fast) },
            Ok(ViewProgress::Removed)
        );
    }
    owner.nest().close_deck(original).unwrap();
    assert!((0..(CAPACITY * 8 + 16)).any(|_| {
        unsafe { owner.advance_installed_deck_retirement(original, Fast) }.unwrap()
            == Progress::Retired
    }));
    assert_eq!(
        owner.nest().observe_memo(mapping.id),
        Err(nest::Error::Gone)
    );
    assert_eq!(nest.observe_deck(original), Err(nest::Error::Gone));
    let logical = nest.locate(owner.id()).observe().unwrap();
    assert_eq!(logical.phase, nest::Phase::Living);
    assert_eq!(Context::current(), Some(Context::BARE));
    owner.begin_delete().unwrap();
    owner.begin_drain().unwrap();
    assert!(
        (0..(CAPACITY * 6 + 2))
            .any(|_| unsafe { owner.advance_retirement() }.unwrap() == Progress::Retired)
    );
    assert_eq!(Context::current(), Some(Context::BARE));
    unsafe {
        (&mut *(&raw mut OWNER)).assume_init_drop();
        (&mut *(&raw mut CONTROL)).assume_init_drop();
    }
    PEER_DATA
        .acquire(|slot| assert!(slot.replace((data, authority)).is_none()))
        .unwrap();
}

#[inline(never)]
pub(super) fn protect_during_close(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &Boot<'_>,
    last_context: nest::DeckId,
    supply: &'static PendPool<CellPermit>,
) {
    use shared_peers::Step as PeerStep;
    static DATA: Data = Data::new();
    static mut CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut ACCESSES: UseStorage<1> = UseStorage::new();
    static RESULT: nest::ProtectCompletion = nest::ProtectCompletion::new();

    let balance = tree.allowance.balance().unwrap();
    let data = unsafe {
        DATA.publish(
            tree,
            &mut *(&raw mut CELL),
            &mut *(&raw mut ACCESSES),
            BASE + (PAGES as u64 - 1) * PAGE,
            supply,
        )
    };
    let authority = DATA.grant(owner, &data);
    let view = DATA.map(owner, data.cell, authority, ADDRESS);
    // The original capacity is still paid for on this same installed
    // owner. Reject replacement without losing the caller's second supply.
    static mut DUPLICATE: SharedPeers<1> = SharedPeers::new();
    let duplicate = &raw mut DUPLICATE;
    let (reason, supply) = owner
        .supply_shared_peers(unsafe { &mut *duplicate })
        .err()
        .unwrap();
    assert_eq!(reason, nest::Error::Capacity);
    assert!(core::ptr::eq(supply, duplicate));
    // A different peer record in the original capacity. The actual fourth
    // hart has claimed it, without writing SATP, when this returns.
    let claimed = shared_peers::claim_replacement(owner, boot);
    assert!(!claimed.closing() && !claimed.returned());
    let installed = Context::current().unwrap();
    let charged = tree.allowance.balance().unwrap();
    let request = owner
        .begin_protect_observed(view, 1, Rights::READ, None, &RESULT, Fast)
        .unwrap();
    assert_eq!(
        unsafe { owner.advance_view(view, Fast) },
        Ok(ViewProgress::Pending)
    );
    owner.qualification().close().unwrap();
    assert_eq!(
        owner.observe_deck(owner.deck()).unwrap().phase,
        nest::Phase::Living
    );
    assert_eq!(RESULT.observe(request), Ok(None));
    assert_eq!(
        unsafe { owner.advance_view(view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(owner.nest().observe_view(view).unwrap().revision, 1);
    // Preserve the independent Qualification check before closing the Nest.
    smp::check_closed_qualification(owner.nest(), last_context);
    assert!(!claimed.closing() && !claimed.returned());
    // Some earlier paths were explicitly pruned. Record which exact
    // allocations still belong to the live root before requesting close.
    let retained = tree.nodes.map(|node| {
        node.is_some_and(|node| node.store.locate(node.allocation).unwrap() == Some(node.id))
    });
    assert!(retained.iter().filter(|present| **present).count() >= FORMAT.levels());
    owner.begin_delete().unwrap();
    assert!(claimed.closing() && !claimed.returned());
    owner.begin_drain().unwrap();
    let check_retained = |owner: &mut Custody<'_, '_>| {
        assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
        assert_eq!(Context::current(), Some(installed));
        assert_eq!(RESULT.observe(request), Ok(None));
        assert!(!claimed.returned());
        assert_eq!(tree.allowance.balance(), Ok(charged));
        for (node, present) in tree.nodes.iter().zip(retained) {
            if present {
                let node = node.unwrap();
                assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
            }
        }
    };
    check_retained(owner);
    shared_peers::advance(1, PeerStep::RejectClosed);
    check_retained(owner);
    shared_peers::advance(1, PeerStep::ReturnClosed);
    assert!(claimed.returned());
    assert_eq!(
        unsafe { owner.advance_view(view, Fast) },
        Ok(ViewProgress::Removed)
    );
    let result = nest::ProtectOutcome::Withdrawn(request);
    assert_eq!(RESULT.observe(request), Ok(Some(result)));
    RESULT.acknowledge(result).unwrap();
    DATA.refund(data, authority);
    assert_eq!(tree.allowance.balance(), Ok(balance));
    metal::boot::treaty::write(
        "PASS qualification-close protect-pending=1 withdrawn-receipt=1 refund=1\n",
    );
}

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    primary: &Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    supply: &'static PendPool<CellPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
    management_supply: &'static PendPool<nest::NestManagement>,
    context_supply: &'static PendPool<nest::DeckPermit>,
) {
    static mut MAJOR_SLOT: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut PEER_SLOT: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut MAJOR_ACCESS: UseStorage<1> = UseStorage::new();
    static mut PEER_ACCESS: UseStorage<3> = UseStorage::new();
    let before = primary.allowance.balance().unwrap();
    let mut peer = Tree {
        first_slot: 2 * CAPACITY,
        allowance: primary.allowance,
        handle: primary.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let node = prepare_working_tree(&mut peer, boot, range, None, &WITNESS);
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    let first = unsafe {
        MAJOR.publish(
            primary,
            &mut *(&raw mut MAJOR_SLOT),
            &mut *(&raw mut MAJOR_ACCESS),
            start,
            supply,
        )
    };
    let second = unsafe {
        PEER.publish(
            primary,
            &mut *(&raw mut PEER_SLOT),
            &mut *(&raw mut PEER_ACCESS),
            start + PAGE,
            supply,
        )
    };
    assert_ne!(first.cell, second.cell);
    assert_ne!(first.allocation, second.allocation);
    let authority = MAJOR.grant(owner, &first);
    let major = MAJOR.map(owner, first.cell, authority, ADDRESS);
    let word = ADDRESS as *mut u64;
    unsafe { word.write_volatile(MAJOR_WORD) };
    smp::distinct_nest(
        root,
        boot.device_tree().unwrap(),
        Peer {
            data: second,
            major,
        },
        reserve_supply,
        management_supply,
        context_supply,
        || {
            assert_eq!(unsafe { word.read_volatile() }, MAJOR_WORD);
            assert_eq!(unsafe { (start as *const u64).read_volatile() }, MAJOR_WORD);
            assert_eq!(
                unsafe { ((start + PAGE) as *const u64).read_volatile() },
                PEER_WORD
            );
            unmap(owner, major);
        },
    );
    let (second, peer_authority) = PEER_DATA.acquire(Option::take).unwrap().unwrap();
    MAJOR.refund(first, authority);
    PEER.refund(second, peer_authority);
    for node in peer.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    assert_eq!(primary.allowance.balance(), Ok(before));
    metal::boot::treaty::write(
        "PASS distinct-nests harts=2 same-va=1 distinct-cells=1 independent-writes=1 primary-unmapped=1 peer-still-live=1 qualification-close-cold=1 qualification-close-pending=1 qualification-close-active=1 exact-refund=1\n",
    );
}
