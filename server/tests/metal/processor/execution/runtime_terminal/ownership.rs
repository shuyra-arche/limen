//! Two harts contend for Emergency before handoff or the armed boot stack after it.
use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
    ops::Range,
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
        boot::treaty::write,
        interrupt::treaty::reception::supervisor::Cause,
        processor::treaty::{
            Dispatchers, InstallError, Interrupt, LaunchRecord, PanicStack, RuntimeEntry,
            RuntimeTrap, Sources, Stack, Startup, arm_secondary, stack,
        },
    },
};

// Let the external observer locate the actual provider functions in this
// linked ELF without depending on Rust symbol mangling.
use metal::processor::{
    entry::riscv64::{LocalPanic, Terminal, Vector},
    execution::riscv64::Execution,
};
use metal_platform::qemu::riscv64::{SupervisorExecution, SupervisorTerminal};

#[used(linker)]
#[unsafe(no_mangle)]
static LIMEN_TEST_RUNTIME_VECTOR: Vector = SupervisorExecution::VECTOR;
#[used(linker)]
#[unsafe(no_mangle)]
static LIMEN_TEST_PANIC_CAPTURE: LocalPanic = SupervisorTerminal::LOCAL_PANIC;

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

enum Scenario {
    Ordinary,
    Emergency,
    Secondary,
}

fn scenario(boot: &Boot<'_>) -> Scenario {
    let tree = boot.device_tree_description().expect("test DTB");
    let mut nodes = tree.nodes();
    let root = nodes.next().expect("test DTB root").id();
    match nodes
        .find(|node| node.parent_id() == Some(root) && node.name() == b"chosen")
        .and_then(|chosen| chosen.property(b"bootargs").unwrap())
    {
        Some(b"limen.runtime-panic-ownership=race\0") => Scenario::Emergency,
        Some(b"limen.runtime-panic-ownership=secondary\0") => Scenario::Secondary,
        _ => Scenario::Ordinary,
    }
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

pub(super) fn check(boot: Boot<'_>) {
    let mode = scenario(&boot);
    CONTEND.store(!matches!(mode, Scenario::Ordinary), Release);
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
    match mode {
        Scenario::Ordinary => {}
        Scenario::Emergency => {
            write("OBS runtime-terminal Emergency contention: both Runtime vectors installed\n");
            RACING.store(true, Release);
            race();
        }
        Scenario::Secondary => handoff(boot.stack_range()),
    }
    write(
        "PASS runtime-panic-ownership: real duplicate refused; both independent runtimes returned\n",
    );
}

fn handoff(boot: Range<usize>) -> ! {
    static mut STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
    static mut SET: Dispatchers<(), 1> = Dispatchers::new();
    static mut ENTRY: MaybeUninit<RuntimeEntry<Range<usize>>> = MaybeUninit::uninit();

    // Only the original hart prepares this independent stack. The peer
    // waits on its own stack. No boot frame or borrow survives the switch.
    unsafe {
        let set = &mut *(&raw mut SET);
        set.supply(0, &mut *(&raw mut STACK)).ok().unwrap();
        let entry = (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(arm_and_race, boot));
        set.bind().run(entry).unwrap()
    }
}

fn arm_and_race(boot: &'static Range<usize>) -> ! {
    // Both harts retain the same Bare image. The boot processor has left
    // the original stack permanently and no terminal claim has run yet.
    assert!(unsafe { arm_secondary(boot.clone()) });
    write("OBS runtime-terminal Secondary contention: original boot stack armed\n");
    RACING.store(true, Release);
    race()
}
