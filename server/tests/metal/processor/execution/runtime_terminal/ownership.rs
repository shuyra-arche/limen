//! Two harts contend for Emergency before handoff or the armed boot stack after it.
use core::{
    arch::{asm, naked_asm},
    sync::atomic::{
        AtomicBool, AtomicU64, AtomicUsize,
        Ordering::{AcqRel, Acquire, Release},
    },
};
use guest::LocalStorage;
use {
    limen_server::{
        entry::{boot::Boot, hook::Binding},
        utils::sync::treaty::Supply,
    },
    metal::{
        interrupt::treaty::reception::supervisor::Cause,
        processor::treaty::{
            InstallError, Interrupt, LaunchRecord, PanicStack, RuntimeTrap, Sources, Stack, Startup,
        },
    },
};

#[unsafe(export_name = "LIMEN_TEST_PEER_STACK")]
static MINOR_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static MINOR_LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);
static FIRST: PanicStack = PanicStack::new();
static SECOND: PanicStack = PanicStack::new();
static READY: AtomicBool = AtomicBool::new(false);
static CONTEND: AtomicBool = AtomicBool::new(false);
static RACING: AtomicBool = AtomicBool::new(false);
static ENTERED: AtomicUsize = AtomicUsize::new(0);
static FAULT_AT: AtomicU64 = AtomicU64::new(0);
static RECEIVED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
static HOOK: Binding<()> = Binding::new((), receive);
static MAJOR_RUNTIME: RuntimeTrap =
    RuntimeTrap::with_panic(HOOK.entry(), Sources::Software, &FIRST);
static DUPLICATE: RuntimeTrap = RuntimeTrap::with_panic(HOOK.entry(), Sources::Software, &FIRST);
static MINOR_RUNTIME: RuntimeTrap =
    RuntimeTrap::with_panic(HOOK.entry(), Sources::Software, &SECOND);

fn controls() -> (usize, usize, usize) {
    let (vector, scratch, root);
    unsafe {
        asm!(
            "csrr {}, stvec",
            "csrr {}, sscratch",
            "csrr {}, satp",
            out(reg) vector, out(reg) scratch, out(reg) root, options(nostack)
        );
    }
    (vector, scratch, root)
}

fn now() -> u64 {
    let time;
    unsafe { asm!("rdtime {}", out(reg) time, options(nostack, nomem)) };
    time
}

fn wait(ready: &AtomicBool) {
    let start = now();
    while !ready.load(Acquire) {
        assert!(
            now().wrapping_sub(start) < 60_000_000,
            "missing real hart acknowledgement"
        );
        core::hint::spin_loop();
    }
}

fn receive(_: &(), interrupt: Interrupt<'_>) {
    assert_eq!(interrupt.cause(), Cause::Software);
    unsafe { asm!("csrci sip, 2", options(nostack)) };
    let hart = interrupt.processor().get();
    if RACING.load(Acquire) {
        assert_eq!(controls().1, 0, "Runtime still owns the first trap frame");
        if ENTERED.fetch_add(1, AcqRel) == 1 {
            FAULT_AT.store(now() + 500_000, Release);
        }
        await_fault(if hart == 0 { hart0_fault } else { hart1_fault });
    }
    RECEIVED[hart].store(true, Release);
}

fn requested(boot: &Boot<'_>, request: &[u8]) -> bool {
    let tree = boot.device_tree_description().expect("test DTB");
    let mut nodes = tree.nodes();
    let root = nodes.next().expect("test DTB root").id();
    nodes
        .find(|node| node.parent_id() == Some(root) && node.name() == b"chosen")
        .and_then(|chosen| chosen.property(b"bootargs").unwrap())
        == Some(request)
}

#[unsafe(naked)]
unsafe extern "C" fn hart0_fault() -> ! {
    naked_asm!(
        "mv sp, zero",
        ".balign 4",
        ".global limen_emergency_hart0_fault",
        "limen_emergency_hart0_fault:",
        ".4byte 0",
        "j limen_emergency_hart0_fault",
    );
}

#[unsafe(naked)]
unsafe extern "C" fn hart1_fault() -> ! {
    naked_asm!(
        "mv sp, zero",
        ".balign 4",
        ".global limen_emergency_hart1_fault",
        "limen_emergency_hart1_fault:",
        ".4byte 0",
        "j limen_emergency_hart1_fault",
    );
}

fn await_fault(fault: unsafe extern "C" fn() -> !) -> ! {
    let start = now();
    let count = loop {
        let count = FAULT_AT.load(Acquire);
        if count != 0 {
            break count;
        }
        assert!(
            now().wrapping_sub(start) < 60_000_000,
            "other Runtime did not capture"
        );
        core::hint::spin_loop();
    };
    while now() < count {
        core::hint::spin_loop();
    }
    // With no returnable stack and scratch busy, the real Runtime vector
    // selects the shared terminal stack. No test trap handler is installed.
    unsafe { fault() }
}

fn raise_software_interrupt() {
    unsafe {
        asm!(
            "csrsi sie, 2",
            "csrsi sip, 2",
            "csrsi sstatus, 2",
            options(nostack)
        );
    }
}

fn race() -> ! {
    raise_software_interrupt();
    panic!("nested terminal fault returned")
}

fn round(hart: usize) {
    let prior = controls();
    raise_software_interrupt();
    wait(&RECEIVED[hart]);
    unsafe { asm!("csrci sstatus, 2", "csrci sie, 2", options(nostack)) };
    assert_eq!(controls(), prior);
}

fn minor(hart: usize, expected: usize) -> ! {
    assert_eq!(hart, expected);
    assert!(MINOR.ready());
    assert_eq!(MINOR.stack_range(), MINOR_STACK.range());
    assert!(MINOR_STACK.range().contains(&sp()));
    let before = controls();
    assert_eq!(before.2, 0);
    assert_eq!(unsafe { DUPLICATE.install() }, Err(InstallError::Context));
    assert_eq!(controls(), before);

    assert_eq!(unsafe { MINOR_RUNTIME.install() }, Ok(()));
    let after = controls();
    assert_ne!(after.0, before.0);
    assert_ne!(after.1, 0);
    assert_eq!(after.2, before.2);
    round(hart);
    READY.store(true, Release);
    if CONTEND.load(Acquire) {
        wait(&RACING);
        race();
    }
    loop {
        unsafe { asm!("wfi", options(nostack, nomem)) };
    }
}

pub(super) fn sp() -> usize {
    let sp;
    unsafe { asm!("mv {}, sp", out(reg) sp, options(nomem, nostack)) };
    sp
}

pub(super) fn install(boot: &Boot<'_>, request: &[u8]) -> bool {
    assert!(boot.stack_range().contains(&sp()));
    let contend = requested(boot, request);
    CONTEND.store(contend, Release);
    let major = boot.processor();
    let peer = (0..2).find(|hart| *hart != major).unwrap();
    assert!(boot.riscv_cpus().cpu(peer as u64).unwrap().enabled());
    let first = FIRST.range();
    let second = SECOND.range();
    assert!(first.end <= second.start || second.end <= first.start);

    assert_eq!(controls().2, 0);
    assert_eq!(unsafe { MAJOR_RUNTIME.install() }, Ok(()));
    let after = controls();
    let harts = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .unwrap();
    unsafe { MINOR.start(peer, minor, peer, &mut Startup::Sbi(harts)) }.unwrap();
    wait(&READY);
    assert!(MINOR.ready());
    assert!(RECEIVED[peer].load(Acquire));
    assert_eq!(controls(), after);
    round(major);
    contend
}

pub(super) fn contend() -> ! {
    RACING.store(true, Release);
    race()
}
