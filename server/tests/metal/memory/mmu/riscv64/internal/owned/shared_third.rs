//! Independently delay the last participant at each publication boundary.
use super::*;
use core::sync::atomic::{
    AtomicUsize,
    Ordering::{Acquire, Release},
};
use limen_server::cross::mapping::internal::Custody;
use limen_server::metal::{
    memory::mmu::internal::Peer,
    platform::description::treaty::devicetree::DeviceTree,
    processor::treaty::{LocalStorage, Minor, RiscvCpus, Stack, Startup},
    sync::treaty::Supply,
};

static STACK: Stack<{ 32 * 1024 }> = Stack::new();
static LOCAL: LocalStorage<5> = LocalStorage::new(Supply::new());
static MINOR: Minor = Minor::new(&STACK, &LOCAL);
static mut SLOT: MaybeUninit<Peer> = MaybeUninit::uninit();
struct Input {
    original: &'static Peer,
    firmware: core::ops::Range<usize>,
    satp: Context,
}
static COMMAND: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn start(owner: &mut Custody<'_, '_>, boot: &Boot<'_>) -> &'static Peer {
    let hart = (0..3)
        .find(|hart| {
            *hart != boot.processor()
                && *hart != smp::peer()
                && boot
                    .riscv_cpus()
                    .cpu(*hart as u64)
                    .is_some_and(|c| c.enabled())
        })
        .unwrap();
    let original = unsafe {
        owner.share_installed_context::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            owner
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS>()
                .unwrap(),
            hart,
            &mut *(&raw mut SLOT),
        )
    }
    .unwrap();
    let input = Input {
        original,
        firmware: boot.device_tree().unwrap(),
        satp: Context::current().unwrap(),
    };
    let hsm = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .unwrap();
    // The minor copies every field before publishing its first acknowledgement.
    unsafe {
        MINOR.start(
            hart,
            worker,
            core::ptr::from_ref(&input).expose_provenance(),
            &mut Startup::Sbi(hsm),
        )
    }
    .unwrap();
    wait(1);
    original
}
fn wait(n: usize) {
    smp::await_condition(|| DONE.load(Acquire) == n, "third shared hart");
}
pub(super) fn advance(n: usize) {
    COMMAND.store(n, Release);
    wait(n);
}

fn worker(hart: usize, argument: usize) -> ! {
    let input = unsafe { &*core::ptr::with_exposed_provenance::<Input>(argument) };
    let original = input.original;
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
    DONE.store(1, Release);
    for n in 2..=5 {
        smp::await_condition(|| COMMAND.load(Acquire) == n, "third hart command");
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
        DONE.store(n, Release);
    }
    loop {
        core::hint::spin_loop();
    }
}
