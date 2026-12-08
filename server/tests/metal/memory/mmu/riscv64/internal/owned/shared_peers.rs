//! Independently advance two paid participants at each publication boundary.
use super::*;
use core::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};
use limen_server::cross::custody::internal::{Custody, SharedAssociations};
use limen_server::metal::{
    memory::mmu::internal::Peer,
    platform::description::treaty::devicetree::DeviceTree,
    processor::treaty::{LocalStorage, Minor, RiscvCpus, Stack, Startup},
    sync::treaty::Supply,
};

static STACKS: [Stack<{ 32 * 1024 }>; 2] = [const { Stack::new() }; 2];
static LOCALS: [LocalStorage<5>; 2] = [const { LocalStorage::new(Supply::new()) }; 2];
static MINORS: [Minor; 2] = [
    Minor::new(&STACKS[0], &LOCALS[0]),
    Minor::new(&STACKS[1], &LOCALS[1]),
];
static mut SLOTS: [MaybeUninit<Peer>; 2] = [const { MaybeUninit::uninit() }; 2];

struct Input {
    original: &'static Peer,
    firmware: core::ops::Range<usize>,
    satp: Context,
    rendezvous: &'static Rendezvous,
}

struct Rendezvous {
    command: AtomicUsize,
    done: AtomicUsize,
}

static SIGNALS: [Rendezvous; 2] = [const {
    Rendezvous {
        command: AtomicUsize::new(0),
        done: AtomicUsize::new(0),
    }
}; 2];

pub(super) fn start(owner: &mut Custody<'_, '_>, boot: &Boot<'_>, index: usize) -> &'static Peer {
    let hart = (0..(SHARE_PEERS + 1))
        .filter(|hart| {
            *hart != boot.processor()
                && *hart != smp::peer()
                && boot
                    .riscv_cpus()
                    .cpu(*hart as u64)
                    .is_some_and(|c| c.enabled())
        })
        .nth(index)
        .expect("actual enabled secondary hart");
    let mut associations = SharedAssociations::<SHARE_ASSOCIATIONS>::new();
    let original = unsafe {
        owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            owner
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
                .unwrap(),
            hart,
            &mut *(&raw mut SLOTS).cast::<MaybeUninit<Peer>>().add(index),
        )
    }
    .unwrap();
    let input = Input {
        original,
        firmware: boot.device_tree().unwrap(),
        satp: Context::current().unwrap(),
        rendezvous: &SIGNALS[index],
    };
    let hsm = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .unwrap();
    // The minor copies every field before publishing its first acknowledgement.
    unsafe {
        MINORS[index].start(
            hart,
            worker,
            core::ptr::from_ref(&input).expose_provenance(),
            &mut Startup::Sbi(hsm),
        )
    }
    .unwrap();
    wait(&SIGNALS[index], 1);
    original
}
fn wait(rendezvous: &Rendezvous, step: usize) {
    smp::await_condition(
        || rendezvous.done.load(Acquire) == step,
        "shared secondary hart",
    );
}
pub(super) fn advance(index: usize, step: usize) {
    let rendezvous = &SIGNALS[index];
    rendezvous.command.store(step, Release);
    wait(rendezvous, step);
}

fn worker(hart: usize, argument: usize) -> ! {
    let input = unsafe { &*core::ptr::with_exposed_provenance::<Input>(argument) };
    let original = input.original;
    let rendezvous = input.rendezvous;
    let satp = input.satp;
    let bytes = unsafe {
        core::slice::from_raw_parts(input.firmware.start as *const u8, input.firmware.len())
    };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let cpu = cpus.cpu(hart as u64).unwrap();
    let mut control = unsafe { admit_context(RiscvMmu::describe(&cpu).unwrap().unwrap()) }.unwrap();
    let mut installation = unsafe { original.bind(&mut control) }.unwrap();
    unsafe { installation.install() }.unwrap();
    assert_eq!(Context::current(), Some(satp));
    assert_eq!(
        unsafe { (shared::VA as *const u64).read_volatile() },
        shared::WORD - 1
    );
    rendezvous.done.store(1, Release);
    for n in 2..=5 {
        smp::await_condition(
            || rendezvous.command.load(Acquire) == n,
            "shared secondary command",
        );
        if n == 5 {
            assert!(original.closing());
            unsafe { installation.withdraw() }.unwrap();
            assert_eq!(Context::current(), Some(Context::BARE));
        } else {
            assert!(installation.synchronize().unwrap());
            if n == 3 {
                shared::read_only();
            }
        }
        rendezvous.done.store(n, Release);
    }
    loop {
        core::hint::spin_loop();
    }
}
