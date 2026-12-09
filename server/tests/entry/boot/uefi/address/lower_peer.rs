//! Two real PEs share a fixed Upper; the minor claims a distinct owned Lower.
use core::{
    arch::asm,
    hint::black_box,
    mem::MaybeUninit,
    ptr::{self, NonNull},
    sync::atomic::{
        AtomicBool, AtomicPtr,
        Ordering::{Acquire, Release},
    },
};
use limen_server::metal::{
    memory::mmu::{
        internal::{
            Peer, PeerSlots, Usage,
            aarch64::{context::Controls, installation::admit_boot_lower},
        },
        table::TableProgress,
    },
    platform::boot::treaty,
    processor::treaty::{LocalStorage, Minor, Stack, Startup},
    sync::treaty::{Supply, TurnMode::Fast},
};

use super::{
    super::{
        super::{BOOT_PAGES, TOP as SWITCH_TOP, VALUE},
        PAGE, native, tables,
    },
    Plan,
    round_trip::{STACK, TARGET, TOP, WORD, limen_lower_witness_stack, marker, page},
};

static STACK_LOW: Stack<{ 96 * 1024 }> = Stack::new();
static LOCAL: LocalStorage<16> = LocalStorage::new(Supply::new());
static MINOR: Minor = Minor::new(&STACK_LOW, &LOCAL);
static mut REGISTRY: PeerSlots<1> = PeerSlots::new();
static mut POSITION: MaybeUninit<Peer> = MaybeUninit::uninit();
static OFFER: AtomicPtr<Peer> = AtomicPtr::new(ptr::null_mut());
static READY: AtomicBool = AtomicBool::new(false);
static DONE: AtomicBool = AtomicBool::new(false);

struct Input {
    boot: Controls,
    kernel: tables::Node,
    target: u64,
}

pub(super) fn check(
    plan: &mut Plan,
    format: native::Format,
    kernel: tables::Node,
    mut startup: Startup,
) {
    let balance = plan.tree.allowance.balance().unwrap();
    let target = page(plan, format, 3, 19);
    let nodes = marker(
        plan,
        format,
        target,
        16,
        plan.image.base + (BOOT_PAGES + super::round_trip::PAGES - 1) * PAGE,
    );
    let input = Input {
        boot: unsafe { Controls::current() },
        kernel,
        target: target.store.material(target.id).unwrap().1.start().get(),
    };
    assert_eq!(input.boot.ttbr0, plan.lower as u64);
    assert_eq!(input.boot.ttbr1, plan.formal as u64);
    let processor = uefi_fixture::target();
    // The existing Minor captures actual startup controls here, before
    // either runtime Lower is installed. Both original startup roots are
    // retained for the whole witness, and the formal Upper is never edited.
    unsafe {
        MINOR.start(
            processor,
            minor,
            ptr::from_ref(&input).expose_provenance(),
            &mut startup,
        )
    }
    .unwrap();
    wait(|| READY.load(Acquire));
    uefi_fixture::inspect_started(&startup, processor);

    let mut control = admit(plan.processor, input.boot);
    let mut usage = unsafe {
        Usage::prepare_boot_lower(
            target.store,
            target.id,
            &mut control,
            branch(input.boot),
            Fast,
        )
    }
    .unwrap();
    unsafe { usage.install() }.unwrap();
    assert_eq!(word(), TARGET);
    assert!(
        usage
            .supply_peer_slots(unsafe { &mut *(&raw mut REGISTRY) })
            .is_ok()
    );
    let offered = unsafe { usage.share_processor(processor, &mut *(&raw mut POSITION)) }.unwrap();
    OFFER.store(ptr::from_ref(offered).cast_mut(), Release);
    wait(|| DONE.load(Acquire));
    assert!(offered.returned());
    assert_eq!(word(), TARGET);
    unsafe { usage.restore() }.unwrap();
    assert_eq!(unsafe { Controls::current() }, input.boot);
    assert!(
        (0..24)
            .any(|_| unsafe { usage.advance_retirement(Fast) }.unwrap() == TableProgress::Complete)
    );
    for node in nodes {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    assert_eq!(plan.tree.allowance.balance(), Ok(balance));
    treaty::write(
        "PASS Arm owned Lower peer: real minor K/T/K, Boot claim refused, fixed Upper, original frame and Boot restored, target pages returned\n",
    );
}

fn branch(boot: Controls) -> NonNull<u64> {
    NonNull::new(ptr::with_exposed_provenance_mut(boot.ttbr0 as usize)).unwrap()
}

fn admit(
    processor: usize,
    boot: Controls,
) -> limen_server::metal::memory::mmu::treaty::LocalContext<'static> {
    unsafe {
        admit_boot_lower(
            processor,
            boot,
            native::HIGH + native::LOWER_SWITCH,
            SWITCH_TOP - 32,
            native::VECTOR,
        )
    }
    .unwrap()
    .0
}

fn wait(mut ready: impl FnMut() -> bool) {
    for _ in 0..100_000_000 {
        if ready() {
            return;
        }
        core::hint::spin_loop();
    }
    panic!("owned Lower peer did not advance");
}

fn minor(processor: usize, input: usize) -> ! {
    uefi_fixture::check_minor(&MINOR, processor);
    let input = unsafe { &*ptr::with_exposed_provenance::<Input>(input) };
    assert_eq!(unsafe { Controls::current() }, input.boot);
    let mut control = admit(processor, input.boot);
    let mut kernel = unsafe {
        Usage::prepare_boot_lower(
            input.kernel.store,
            input.kernel.id,
            &mut control,
            branch(input.boot),
            Fast,
        )
    }
    .unwrap();
    unsafe { kernel.install() }.unwrap();
    let controls = unsafe { Controls::current() };
    let physical = input
        .kernel
        .store
        .material(input.kernel.id)
        .unwrap()
        .1
        .start()
        .get();
    assert_ne!(physical, input.boot.ttbr0);
    assert_ne!(physical, input.target);
    assert_eq!(
        controls,
        Controls {
            ttbr0: physical,
            tcr: (input.boot.tcr & !0x3f) | 16,
            ..input.boot
        }
    );
    assert_eq!(word(), VALUE);
    READY.store(true, Release);
    let mut trip = Trip {
        kernel: &mut kernel,
        controls,
        target: input.target,
    };
    unsafe { limen_lower_witness_stack((&raw mut trip).cast(), run, TOP) };
    unsafe { kernel.restore() }.unwrap();
    assert_eq!(unsafe { Controls::current() }, input.boot);
    kernel.finish(Fast).unwrap();
    DONE.store(true, Release);
    loop {
        core::hint::spin_loop();
    }
}

struct Trip<'a, 'control> {
    kernel: &'a mut Usage<'control, 'static, limen_server::basis::cell::table::CellPage>,
    controls: Controls,
    target: u64,
}

fn word() -> u64 {
    unsafe { ptr::with_exposed_provenance::<u64>(WORD).read_volatile() }
}

extern "C" fn run(raw: *mut ()) {
    let trip = unsafe { &mut *raw.cast::<Trip<'_, '_>>() };
    let mut offered = ptr::null_mut();
    wait(|| {
        offered = OFFER.load(Acquire);
        !offered.is_null()
    });
    let peer = unsafe { &*offered };
    let frame = VALUE.rotate_left(11);
    let witness = black_box(&raw const frame);
    assert!((STACK..TOP).contains(&witness.addr()));
    let observe = || {
        let (sp, vector): (usize, u64);
        unsafe {
            asm!("mov {}, sp", "mrs {}, vbar_el1", out(reg) sp, out(reg) vector,
                 options(nostack, nomem, preserves_flags));
        }
        assert!((STACK..TOP).contains(&sp));
        assert_eq!(unsafe { witness.read_volatile() }, frame);
        (unsafe { Controls::current() }, vector)
    };
    let (kernel, vector) = observe();
    assert_eq!(kernel, trip.controls);
    assert_eq!(word(), VALUE);
    unsafe { native::expect_unmapped(STACK - PAGE) };
    unsafe { peer.verify_owned_is_not_boot(trip.kernel) };
    let mut loan = unsafe { peer.bind_over(trip.kernel) }.unwrap();
    assert_eq!(observe(), (kernel, vector));
    assert!(!peer.returned());
    unsafe { loan.install() }.unwrap();
    assert_eq!(
        observe(),
        (
            Controls {
                ttbr0: trip.target,
                ..kernel
            },
            vector
        )
    );
    assert_eq!(word(), TARGET);
    unsafe { native::expect_unmapped(STACK - PAGE) };
    assert!(!peer.returned());
    unsafe { loan.withdraw() }.unwrap();
    assert_eq!(observe(), (kernel, vector));
    assert_eq!(word(), VALUE);
    assert!(peer.returned());
}
