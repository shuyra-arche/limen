//! The routed sender runs fixed-local on a separate hart, with its own
//! installation, Cage, stack and writable bytes at the receiver's addresses.

use super::*;
use core::sync::atomic::{
    AtomicBool,
    Ordering::{Acquire, Release},
};
use limen_server::{
    basis::{
        cage::CageLocator,
        mapping::{DeckId, DeckPermit},
        pend::HoldingAccess,
        unit::UnitId,
    },
    cross::{
        custody::internal::{DeckSlot, Progress as CpuProgress, Source},
        founding::create_user_local,
        occupancy::{entry, leave},
        participation,
    },
    units::{
        delivery::{Domain, Provider},
        request::RouteAccess,
    },
    utils::sync::treaty::TurnLock,
};
use metal::processor::treaty::user::Image;

static SOURCE: Source = Source::new(&QUALIFICATION);
type Grant = HoldingAccess<DeckPermit>;

pub(super) struct Sender<'a> {
    tree: Tree<'a>,
    custody: RootCustody,
    permit: Grant,
}

#[inline(never)]
pub(super) fn install<'a>(
    owner: &mut Custody<'_, '_>,
    nest: &'static NestStorage,
    primary: &Tree<'a>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    receiver: DeckId,
    supply: &'static PendPool<DeckPermit>,
) -> Sender<'a> {
    static ADMIN: HoldingSlot<DeckPermit> = HoldingSlot::new();
    static CLOSE: DeckClose = DeckClose::new();
    let mut tree = Tree {
        first_slot: 5 * CAPACITY,
        allowance: primary.allowance,
        handle: primary.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let node = prepare_tree(&mut tree, boot, range, None, &WITNESS, |tree, writable| {
        tree.identity(writable, LeafAccess::ReadWrite);
        user::map_sender(tree);
    });
    let address = node.store.material(node.id).unwrap().1.start();
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
    let (mut custody, permit, _) = owner
        .create_bindable_deck(
            root,
            DeckPublication::new(RootSupply::new(supply, &ADMIN), &CLOSE),
            Fast,
        )
        .ok()
        .unwrap();
    let id = custody.deck();
    assert_ne!(id, receiver);
    assert_ne!(id, owner.deck());
    let hart = shared_peers::hart(boot, 0);
    custody.offer(hart, &SOURCE).unwrap();
    issue(Work::Install(nest, id, address, permit));
    assert_eq!(custody.observe_use(), Ok(Some(Use::Installed(hart))));
    Sender {
        tree,
        custody,
        permit,
    }
}

impl Sender<'_> {
    pub(super) fn retire(mut self, nest: &'static NestStorage) {
        let id = self.custody.deck();
        for slot in 0..SHARE_MEMBERS {
            assert_eq!(nest.deck_member_at(id, slot), Ok(None));
        }
        nest.close_deck_authorized(self.permit, Fast).unwrap();
        issue(Work::Withdraw);
        assert_eq!(self.custody.observe_use(), Ok(Some(Use::Returned)));
        assert!(
            (0..CAPACITY * 8 + 4)
                .any(|_| self.custody.advance_retirement().unwrap() == Progress::Retired)
        );
        assert_eq!(nest.observe_deck(id), Err(mapping::Error::Gone));
        for node in self.tree.nodes.iter().flatten() {
            assert_eq!(node.store.locate(node.allocation), Ok(None));
        }
        self.permit.release().unwrap();
        metal::boot::treaty::write(
            "PASS routed Cage/Copy: independent Deck, private bytes and sender root returned\n",
        );
    }
}

// The Major installs before starting the receiver's checked sequence and
// withdraws only after its final acknowledgement. In between, the receiver
// exclusively drives the sender's local Unit through its normal physical Leave.
enum Work {
    Install(&'static NestStorage, DeckId, PhysicalAddress, Grant),
    Create(Image, CageLocator),
    Depart(UnitId),
    Deliver(&'static Provider<1, 1, 1>, Domain, RouteAccess),
    Withdraw,
}

static WORK: TurnLock<Option<Work>> = TurnLock::new(None);
static PENDING: AtomicBool = AtomicBool::new(false);
static AT_START: AtomicBool = AtomicBool::new(false);
static CREATED: TurnLock<Option<UnitId>> = TurnLock::new(None);

fn start(work: Work) {
    WORK.acquire(|slot| assert!(slot.replace(work).is_none()))
        .unwrap();
    PENDING.store(true, Release);
}

fn issue(work: Work) {
    start(work);
    smp::await_condition(|| !PENDING.load(Acquire), "sender response");
}

fn receive() -> Work {
    smp::await_condition(|| PENDING.load(Acquire), "sender request");
    WORK.acquire(|slot| slot.take().unwrap()).unwrap()
}

pub(super) fn create(image: Image, cage: CageLocator) -> UnitId {
    issue(Work::Create(image, cage));
    CREATED.acquire(|slot| slot.take().unwrap()).unwrap()
}

pub(super) fn depart(unit: UnitId) {
    issue(Work::Depart(unit));
}

/// Hand the departed sender Call to the other resident dispatcher. The two
/// workers start together and use ordinary service, revocation or End Turns.
/// Return the sole Route owner only after that dispatcher has finished.
pub(super) fn race(
    service: &'static Provider<1, 1, 1>,
    domain: Domain,
    route: RouteAccess,
    compete: impl FnOnce(),
) -> RouteAccess {
    start(Work::Deliver(service, domain, route));
    smp::await_condition(|| AT_START.load(Acquire), "delivery worker ready");
    AT_START.store(false, Release);
    compete();
    smp::await_condition(|| !PENDING.load(Acquire), "delivery worker return");
    let Work::Deliver(_, _, route) = WORK.acquire(|slot| slot.take().unwrap()).unwrap() else {
        panic!("missing delivery route")
    };
    route
}

pub(super) fn run(slot: &'static DeckSlot) {
    let exec = smp::execution();
    participation::attach(&exec.room, &exec.dispatchers).unwrap();
    let Work::Install(nest, id, address, permit) = receive() else {
        panic!("missing sender root");
    };
    slot.claim(nest, id, &SOURCE).unwrap();
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Installed));
    assert_eq!(Context::current(), Context::paged(FORMAT, address));
    user::install_sender_trap();
    user::appoint_sender(slot, id);
    let binding = slot.execution_binding(id).unwrap();
    loop {
        PENDING.store(false, Release);
        match receive() {
            Work::Create(image, cage) => {
                // Both immutable leaves and the private writable leaves stay
                // installed until after Ended and the last physical departure.
                let unit = unsafe {
                    create_user_local(
                        &exec.units,
                        limen_server::entry::hook::user(image),
                        binding,
                        permit,
                        cage,
                    )
                }
                .unwrap();
                CREATED
                    .acquire(|slot| assert!(slot.replace(unit).is_none()))
                    .unwrap();
            }
            Work::Depart(unit) => {
                assert_eq!(Context::current(), Context::paged(FORMAT, address));
                let call = entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
                    .unwrap()
                    .unwrap();
                assert_eq!(call.unit(), unit);
                leave::vacate(&exec.units, &exec.room, &exec.dispatchers, call).unwrap();
            }
            Work::Deliver(service, domain, route) => {
                AT_START.store(true, Release);
                smp::await_condition(|| !AT_START.load(Acquire), "delivery race start");
                assert_eq!(
                    service.service_call(domain, &route, &exec.room, &exec.dispatchers),
                    Ok(true)
                );
                WORK.acquire(|slot| {
                    assert!(
                        slot.replace(Work::Deliver(service, domain, route))
                            .is_none()
                    )
                })
                .unwrap();
            }
            Work::Withdraw => break,
            Work::Install(..) => panic!("sender root already installed"),
        }
    }
    // The Major has already closed this Deck. Only the native return remains.
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Returned));
    assert_eq!(Context::current(), Some(Context::BARE));
    PENDING.store(false, Release);
}
