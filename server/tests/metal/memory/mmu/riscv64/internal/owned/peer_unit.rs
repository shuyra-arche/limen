//! One real Kernel Unit is occupied on K, entered on T, and settled on K.
use super::*;
use core::{
    ops::Range,
    sync::atomic::{
        AtomicU64,
        Ordering::{Acquire, Release},
    },
};
use guest::execution::Resident;
use limen_server::{
    basis::{nest::DeckPermit, pend::HoldingAccess, unit::End},
    cross::{
        admission,
        continuation::{Current, ending},
        custody::internal::{Binding, SharedAssociations, SharedPeers},
        founding::create_with_context_permit,
        occupancy::{self, leave, peer, prepared},
    },
    metal::{
        memory::mmu::{internal::Peer, table::TableProgress},
        platform::description::treaty::devicetree::DeviceTree,
        processor::treaty::RiscvCpus,
        sync::treaty::TurnLock,
    },
};

struct Input {
    kernel: QualifiedRoot<CellPage>,
    kernel_satp: Context,
    target_satp: Context,
    firmware: Range<usize>,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    founding: &'static Peer,
}

static INPUT: TurnLock<Option<Input>> = TurnLock::new(None);
static OFFER: TurnLock<Option<&'static Peer>> = TurnLock::new(None);
static RETURNED: TurnLock<Option<QualifiedRoot<CellPage>>> = TurnLock::new(None);
static FOUNDED: AtomicU64 = AtomicU64::new(0);
static WITHDRAWN: AtomicU64 = AtomicU64::new(0);
static TARGET: AtomicU64 = AtomicU64::new(0);
static RAN: AtomicU64 = AtomicU64::new(0);
static YIELDED: AtomicU64 = AtomicU64::new(0);
static FRAME: AtomicU64 = AtomicU64::new(0);
const FRAME_WORD: u64 = 0x935f_74d2_10b3_9626;
static mut PAID_PEERS: SharedPeers<1> = SharedPeers::new();
static mut FIRST: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut CLOSED: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut NEXT: MaybeUninit<Peer> = MaybeUninit::uninit();
static mut RESUME: MaybeUninit<Peer> = MaybeUninit::uninit();

fn offer(owner: &mut Custody<'_, '_>, slot: &'static mut MaybeUninit<Peer>) -> &'static Peer {
    let mut scratch = SharedAssociations::<2>::new();
    let prepared = owner
        .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut scratch)
        .unwrap();
    unsafe {
        owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            prepared,
            smp::peer(),
            slot,
        )
    }
    .unwrap()
}

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    permit: HoldingAccess<DeckPermit>,
) {
    let original = tree.allowance.balance().unwrap();
    let mut kernel = Tree {
        first_slot: CAPACITY,
        allowance: tree.allowance,
        handle: tree.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let node = prepare_working_tree(&mut kernel, boot, range, None, &REPLACEMENT);
    let physical = node.store.material(node.id).unwrap().1.start();
    let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
    let target_satp = Context::current().unwrap();
    let kernel_satp = Context::paged(FORMAT, physical).unwrap();
    assert_ne!(target_satp, kernel_satp);
    TARGET.store(target_satp.bits(), Release);
    owner
        .supply_shared_peers(unsafe { &mut *(&raw mut PAID_PEERS) })
        .ok()
        .unwrap();
    let founding = offer(owner, unsafe { &mut *(&raw mut FIRST) });
    let input = Input {
        kernel: root,
        kernel_satp,
        target_satp,
        firmware: boot.device_tree().unwrap(),
        binding: owner.execution_binding(),
        permit,
        founding,
    };
    INPUT
        .acquire(|slot| assert!(slot.replace(input).is_none()))
        .unwrap();
    smp::start_peer_unit_switch();
    smp::await_condition(
        || FOUNDED.load(Acquire) == 1,
        "original Unit published on target",
    );
    assert!(founding.returned());
    assert_eq!(RAN.load(Acquire), 0);
    let closed = offer(owner, unsafe { &mut *(&raw mut CLOSED) });
    OFFER
        .acquire(|slot| assert!(slot.replace(closed).is_none()))
        .unwrap();
    smp::await_condition(
        || WITHDRAWN.load(Acquire) == 1,
        "rejected branch withdrew its native use",
    );
    assert!(closed.returned());
    assert_eq!(RAN.load(Acquire), 0);
    let dispatch = offer(owner, unsafe { &mut *(&raw mut NEXT) });
    OFFER
        .acquire(|slot| assert!(slot.replace(dispatch).is_none()))
        .unwrap();
    smp::await_condition(|| YIELDED.load(Acquire) == 1, "old Yield settled on K");
    assert_eq!(RAN.load(Acquire), 1);
    assert!(dispatch.returned());
    let resumed = offer(owner, unsafe { &mut *(&raw mut RESUME) });
    OFFER
        .acquire(|slot| assert!(slot.replace(resumed).is_none()))
        .unwrap();
    smp::wait_peer_unit_switch();
    assert_eq!(RAN.load(Acquire), 2);
    assert!(resumed.returned());
    assert_eq!(Context::current(), Some(target_satp));
    let kernel_root = RETURNED.acquire(|slot| slot.take().unwrap()).unwrap();
    assert_eq!(kernel_root.id(), node.id);
    let mut retirement = kernel_root.begin_retirement(Fast).ok().unwrap();
    assert!(
        (0..(CAPACITY * 8 + 4))
            .any(|_| retirement.advance(Fast).unwrap() == TableProgress::Complete)
    );
    assert_eq!(tree.allowance.balance(), Ok(original));
    for node in kernel.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    limen_server::metal::platform::boot::treaty::write(
        "PASS actual peer Unit: occupied on K, closed-T rollback without Leave, fresh occupancy entered on T, Yield and exact frame resumed, K restored before each Leave settlement\n",
    );
}

fn wait_offer() -> &'static Peer {
    let mut offered = None;
    smp::await_condition(
        || {
            offered = OFFER.acquire(|slot| slot.take()).unwrap();
            offered.is_some()
        },
        "original owner supplied dispatch peer",
    );
    offered.unwrap()
}

fn observe(root: Context, word: u64) {
    assert_eq!(Context::current(), Some(root));
    assert_eq!(unsafe { (ALIAS as *const u64).read_volatile() }, word);
}

#[inline(never)]
fn unit_body(current: &mut Current) -> u64 {
    let physical_stack: usize;
    unsafe { asm!("mv {}, sp", out(reg) physical_stack, options(nostack, nomem)) };
    assert!(smp::client_stack().contains(&physical_stack));
    assert_eq!(current.occupancy().unwrap().processor(), smp::peer());
    let satp = Context::from_bits(TARGET.load(Acquire)).unwrap();
    observe(satp, WITNESS.0[0]);
    assert_eq!(RAN.fetch_add(1, Release), 0);
    let original = current.occupancy().unwrap();
    let frame_word = FRAME_WORD;
    let frame = &raw const frame_word;
    assert!(smp::client_stack().contains(&frame.addr()));
    FRAME.store(frame.addr() as u64, Release);

    current.yield_now().unwrap();

    let resumed = current.occupancy().unwrap();
    assert_eq!(resumed.unit(), original.unit());
    assert_eq!(resumed.admission(), original.admission());
    assert_eq!(resumed.processor(), original.processor());
    assert_ne!(resumed, original);
    assert_eq!(FRAME.load(Acquire), frame.addr() as u64);
    assert_eq!(unsafe { frame.read_volatile() }, FRAME_WORD);
    observe(satp, WITNESS.0[0]);
    assert_eq!(RAN.fetch_add(1, Release), 1);
    WITNESS.0[0]
}

#[inline(never)]
pub(super) fn run(execution: &'static Resident) {
    let Input {
        kernel,
        kernel_satp,
        target_satp,
        firmware,
        binding,
        permit,
        founding,
    } = INPUT.acquire(|slot| slot.take().unwrap()).unwrap();
    let original_stack = execution.dispatchers.resident_stack_range().unwrap();
    let bytes = unsafe { core::slice::from_raw_parts(firmware.start as *const u8, firmware.len()) };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let mmu = RiscvMmu::describe(&cpus.cpu(smp::peer() as u64).unwrap())
        .unwrap()
        .unwrap();
    let mut control = unsafe { admit_context(mmu) }.unwrap();
    let mut kernel = unsafe { kernel.bind(&mut control, Fast) }
        .map_err(|(_, e)| e)
        .unwrap();
    unsafe { kernel.install() }.unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    let unit = {
        let mut target = unsafe { founding.bind_over(&mut kernel) }.unwrap();
        unsafe { target.install() }.unwrap();
        observe(target_satp, WITNESS.0[0]);
        let unit = unsafe {
            create_with_context_permit(&execution.units, unit_body, binding, permit, None)
        }
        .unwrap();
        unsafe { target.withdraw() }.unwrap();
        observe(kernel_satp, REPLACEMENT.0[0]);
        unit
    };
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    FOUNDED.store(1, Release);
    let units = &execution.units;
    let room = &execution.room;
    let set = &execution.dispatchers;

    // Even after a real target install, closing its exact Peer defeats the
    // final entry check. K must be restored before Room can recycle Ready.
    let closing = wait_offer();
    let mut withdrawn = unsafe { peer::prepare(units, room, set, &mut kernel, closing) }
        .unwrap()
        .unwrap();
    let unused = withdrawn.occupancy();
    withdrawn.install().unwrap();
    observe(target_satp, WITNESS.0[0]);
    closing.close();
    assert_eq!(
        withdrawn.enter(execution.terminal),
        Err(occupancy::Error::Nest(nest::Error::Shut))
    );
    let mut withdrawn = match withdrawn.finish() {
        Err((occupancy::Error::Protection, original)) => original,
        _ => panic!("unentered target still owes restoration"),
    };
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, unused),
        Err(occupancy::Error::Busy)
    );
    withdrawn.restore().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(withdrawn.finish().map_err(|(e, _)| e), Ok(None));
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, unused),
        Err(occupancy::Error::Gone)
    );
    WITHDRAWN.store(1, Release);

    let offered = wait_offer();
    let mut duty = unsafe { peer::prepare(units, room, set, &mut kernel, offered) }
        .unwrap()
        .unwrap();
    let occupancy = duty.occupancy();
    assert_eq!(occupancy.unit(), unit);
    assert_eq!(occupancy.admission(), unused.admission());
    assert_ne!(occupancy, unused);
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(
        duty.enter(execution.terminal),
        Err(occupancy::Error::Protection)
    );
    assert_eq!(
        prepared::withdraw(units, room, set, occupancy),
        Err(occupancy::Error::Gone)
    );
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(RAN.load(Acquire), 0);

    duty.install().unwrap();
    observe(target_satp, WITNESS.0[0]);
    duty.enter(execution.terminal).unwrap();
    assert_eq!(set.resident_stack_range(), Ok(original_stack.clone()));
    assert_eq!(RAN.load(Acquire), 1);
    observe(target_satp, WITNESS.0[0]);
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Busy)
    );
    let mut duty = match duty.finish() {
        Err((occupancy::Error::Protection, original)) => original,
        _ => panic!("original Leave must stay retained until predecessor restoration"),
    };
    duty.restore().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(set.resident_stack_range(), Ok(original_stack.clone()));
    assert_eq!(duty.finish().map_err(|(e, _)| e), Ok(Some(occupancy)));
    assert_eq!(set.pending_leave(), Ok(Some(occupancy)));
    leave::vacate(units, room, set, occupancy).unwrap();
    assert_eq!(
        units.lifecycle(unit),
        Ok(limen_server::basis::unit::Lifecycle::Living)
    );
    assert_eq!(set.pending_leave(), Ok(None));
    assert!(matches!(
        unsafe { peer::prepare(units, room, set, &mut kernel, offered) },
        Err(occupancy::Error::Nest(nest::Error::Shut))
    ));
    YIELDED.store(1, Release);

    let next_offer = wait_offer();
    let mut resumed = unsafe { peer::prepare(units, room, set, &mut kernel, next_offer) }
        .unwrap()
        .unwrap();
    let next = resumed.occupancy();
    assert_eq!(next.unit(), unit);
    assert_eq!(next.admission(), occupancy.admission());
    assert_ne!(next, occupancy);
    assert_eq!(
        leave::vacate(units, room, set, occupancy),
        Err(occupancy::Error::Gone)
    );
    observe(kernel_satp, REPLACEMENT.0[0]);
    resumed.install().unwrap();
    observe(target_satp, WITNESS.0[0]);
    resumed.enter(execution.terminal).unwrap();
    assert_eq!(RAN.load(Acquire), 2);
    assert_eq!(set.pending_leave(), Ok(None));
    assert_eq!(
        leave::vacate(units, room, set, next),
        Err(occupancy::Error::Busy)
    );
    resumed.restore().unwrap();
    observe(kernel_satp, REPLACEMENT.0[0]);
    assert_eq!(set.resident_stack_range(), Ok(original_stack));
    assert_eq!(resumed.finish().map_err(|(e, _)| e), Ok(Some(next)));
    leave::vacate(units, room, set, next).unwrap();
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(
        units.reap(unit),
        Ok(End::Returned {
            value: WITNESS.0[0]
        })
    );
    unsafe { kernel.restore() }.unwrap();
    let kernel = kernel.detach(Fast).map_err(|(_, e)| e).unwrap();
    RETURNED
        .acquire(|slot| assert!(slot.replace(kernel).is_none()))
        .unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
}
