//! Two-Hart execution and departure evidence for the module guest.

use core::{
    arch::asm,
    hint::spin_loop,
    ptr,
    sync::atomic::{
        AtomicPtr, AtomicU8, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use guest::LocalStorage;
use metal::processor::treaty::{LaunchRecord, Stack, Startup};
use {
    limen_server::{entry::boot::Boot, utils::sync::treaty::Supply},
    metal::{
        memory::mmu::internal::riscv64::{
            context::Context, description::RiscvMmu, format::Format, installation::admit_context,
        },
        module::treaty::ModuleUse,
        processor::description::riscv64::isa::{RiscvExtension, RiscvIsa},
    },
    metal_riscv64::mmu::encoder::Encoder,
};

use super::mapping;

const HART_STATE_MANAGEMENT: usize = 0x0048_534d;
const HART_STOP: usize = 1;
const HART_STATUS: usize = 2;
const STARTED: usize = 0;
const STOPPED: usize = 1;
const STOP_PENDING: usize = 3;

#[repr(u8)]
#[derive(Clone, Copy)]
enum Phase {
    Idle,
    Initial,
    FirstReturned,
    Successor,
    Departed,
}

static STACKS: [Stack<{ 32 * 1024 }>; 3] = [const { Stack::new() }; 3];
static LOCALS: [LocalStorage<5>; 3] = [const { LocalStorage::with_idle(Supply::new()) }; 3];
static MINORS: [LaunchRecord; 3] = [
    LaunchRecord::new(&STACKS[0], &LOCALS[0]),
    LaunchRecord::new(&STACKS[1], &LOCALS[1]),
    LaunchRecord::new(&STACKS[2], &LOCALS[2]),
];
static PHASE: AtomicU8 = AtomicU8::new(Phase::Idle as u8);
static ROOTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static ENTRY: AtomicU64 = AtomicU64::new(0);
static ENCODER: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());
static RETURNS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub fn check<'a>(boot: &Boot<'a>, modes: &[Format]) -> [RiscvMmu<'a>; 2] {
    let major = boot.processor();
    assert!(major < 2);
    let minor = 1 - major;
    let tree = boot.device_tree_description().unwrap();
    let cpus = boot.riscv_cpus();
    let count = tree
        .nodes()
        .filter(|node| {
            node.parent_id() == Some(cpus.source())
                && node.string(b"device_type").unwrap() == Some(b"cpu")
        })
        .count();
    assert_eq!(count, 2);
    let descriptions = [major, minor].map(|hart| {
        let cpu = cpus.cpu(hart as u64).unwrap();
        assert!(cpu.enabled());
        let mmu = RiscvMmu::describe(&cpu).unwrap().unwrap();
        assert!(modes.iter().all(|&mode| mmu.maximum().supports(mode)));
        let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
        assert!(isa.has(RiscvExtension::InstructionFence));
        assert_eq!(mmu.hart(), hart as u64);
        mmu
    });
    assert!(
        boot.sbi_services()
            .hart_state_management()
            .unwrap()
            .is_some()
    );
    assert_eq!(status(major), STARTED);
    assert_eq!(status(minor), STOPPED);
    descriptions
}

fn advance(phase: Phase) {
    PHASE.store(phase as u8, Release);
}

fn wait(phase: Phase) {
    while PHASE.load(Acquire) < phase as u8 {
        spin_loop();
    }
}

/// Calls the retained geometry provider and its typed dependent from both
/// live roots on the minor. The major callback runs after the initial calls
/// have returned. Both borrows remain live until firmware confirms that exact
/// Hart has left supervisor mode and stopped.
///
/// # Safety
///
/// The caller keeps both roots, the launch record, stacks and module maps
/// intact. Both contexts preserve the current image and the complete binding.
/// Only this fixture starts the minor, and it does not start it again after
/// the stop receipt. The held interface has the scalar geometry entry ABI.
pub unsafe fn exercise(
    description: RiscvMmu<'_>,
    service: metal::firmware::treaty::sbi::HartService,
    roots: [Context; 2],
    held: &ModuleUse<'_>,
    encoder: &Encoder<'_>,
    first_returned: impl FnOnce(),
) -> [u64; 2] {
    let peer = usize::try_from(description.hart()).unwrap();
    assert_eq!(PHASE.load(Relaxed), Phase::Idle as u8);
    assert_ne!(roots[0], roots[1]);
    let mode = roots[0].mode().unwrap();
    assert_eq!(roots[1].mode(), Some(mode));
    let minor = &MINORS[mode.levels() - 3];
    for (place, root) in ROOTS.iter().zip(roots) {
        place.store(root.bits(), Relaxed);
    }
    ENTRY.store(held.entry().get(), Relaxed);
    ENCODER.store(shared_pointer(encoder), Relaxed);
    advance(Phase::Initial);
    // The launch argument retains the exact peer's checked description until
    // the HSM stop receipt; the peer admits its own local translation access.
    let argument = ptr::from_ref(&description).expose_provenance();
    unsafe { minor.start(peer, run, argument, &mut Startup::Sbi(service)) }.unwrap();
    wait(Phase::FirstReturned);
    assert!(minor.ready());
    assert_eq!(status(peer), STARTED);
    first_returned();
    advance(Phase::Successor);
    wait(Phase::Departed);
    loop {
        match status(peer) {
            STOPPED => break,
            STARTED | STOP_PENDING => spin_loop(),
            other => panic!("unexpected minor Hart state {other}"),
        }
    }
    ENCODER.store(ptr::null_mut(), Relaxed);
    advance(Phase::Idle);
    RETURNS.each_ref().map(|value| value.load(Relaxed))
}

fn shared_pointer<T: Sync>(value: &T) -> *mut () {
    ptr::from_ref(value).cast_mut().cast()
}

fn run(hart: usize, argument: usize) -> ! {
    wait(Phase::Initial);
    let description = unsafe { *ptr::with_exposed_provenance::<RiscvMmu<'_>>(argument) };
    assert_eq!(hart as u64, description.hart());
    let mut translation = unsafe { admit_context(description) }.unwrap();
    let [initial, successor] = ROOTS
        .each_ref()
        .map(|root| Context::from_bits(root.load(Relaxed)).unwrap());
    let entry = ENTRY.load(Relaxed);
    // The two checked contexts preserve this stack, this code and the
    // published modules. Each switch synchronizes this Hart's own fetch.
    unsafe { mapping::switch_context(&mut translation, Context::BARE, initial) };
    let query = unsafe { core::mem::transmute::<u64, unsafe extern "C" fn() -> u64>(entry) };
    RETURNS[0].store(unsafe { query() }, Relaxed);
    let pointer = ENCODER.load(Relaxed).cast::<Encoder<'_>>();
    assert!(!pointer.is_null());
    // The launcher owns the shared borrow until HSM confirms our departure.
    let encoder = unsafe { &*pointer };
    let physical = successor.root().unwrap();
    assert_eq!(unsafe { encoder.context(physical) }, Some(successor));
    advance(Phase::FirstReturned);

    wait(Phase::Successor);
    unsafe { mapping::switch_context(&mut translation, initial, successor) };
    RETURNS[1].store(unsafe { query() }, Relaxed);
    assert_eq!(unsafe { encoder.context(physical) }, Some(successor));
    // Leave the shared address spaces and close prior translation and fetch
    // effects locally, before the major may edit either root.
    unsafe { mapping::switch_context(&mut translation, successor, Context::BARE) };
    advance(Phase::Departed);
    let (error, _) = hsm(HART_STOP, 0);
    panic!("minor HSM stop returned {error}");
}

fn status(hart: usize) -> usize {
    let (error, state) = hsm(HART_STATUS, hart);
    assert_eq!(error, 0);
    state
}

fn hsm(function: usize, argument: usize) -> (isize, usize) {
    let (error, value);
    unsafe {
        asm!(
            "ecall",
            inlateout("a0") argument => error,
            lateout("a1") value,
            in("a6") function,
            in("a7") HART_STATE_MANAGEMENT,
            options(nostack),
        )
    };
    (error, value)
}
