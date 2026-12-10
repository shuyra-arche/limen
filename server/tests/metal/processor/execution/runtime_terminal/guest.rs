//! The same real RV64 runtime entry in ordinary and terminal executions.
use core::{
    arch::{asm, naked_asm},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};
use limen_server::{
    entry::{boot::Boot, hook::Binding},
    metal::{
        interrupt::riscv64::internal::supervisor::Cause,
        platform::boot::treaty::write,
        processor::treaty::{Interrupt, PanicStack, RuntimeTrap, Sources},
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Ordinary,
    Direct,
    Nested,
    Local,
    LocalNested,
}

static NESTED: AtomicBool = AtomicBool::new(false);

static CAPTURED: AtomicBool = AtomicBool::new(false);
static HOOK: Binding<()> = Binding::new((), receive);
static RUNTIME: RuntimeTrap = RuntimeTrap::new(HOOK.entry(), Sources::Software);
#[unsafe(no_mangle)]
static limen_runtime_terminal_panic: PanicStack = PanicStack::new();
static LOCAL: RuntimeTrap = RuntimeTrap::with_panic(
    HOOK.entry(),
    Sources::Software,
    &limen_runtime_terminal_panic,
);

fn receive(_: &(), interrupt: Interrupt<'_>) {
    assert_eq!(interrupt.cause(), Cause::Software);
    let scratch: usize;
    unsafe {
        asm!(
            "csrr {scratch}, sscratch",
            "csrci sip, 2",
            scratch = out(reg) scratch,
            options(nostack)
        );
    }
    assert_eq!(scratch, 0, "the first capture still owns the normal stack");
    assert!(!CAPTURED.swap(true, Relaxed));
    if NESTED.load(Relaxed) {
        write("OBS runtime-terminal nested: original software capture, scratch busy\n");
        unsafe { invalid_stack() };
    }
}

#[unsafe(naked)]
unsafe extern "C" fn invalid_stack() -> ! {
    naked_asm!(
        "mv sp, zero",
        ".balign 4",
        ".globl limen_runtime_terminal_fault_pc",
        "limen_runtime_terminal_fault_pc:",
        ".4byte 0",
        "j limen_runtime_terminal_fault_pc",
    );
}

fn mode(boot: &Boot<'_>) -> Mode {
    // QEMU supplies -append as /chosen/bootargs in the actual handoff.
    // This option belongs to this guest fixture, not to Limen's Boot API.
    let tree = boot.device_tree_description().expect("test DTB");
    let mut nodes = tree.nodes();
    let root = nodes.next().expect("test DTB root").id();
    let mut chosen = None;
    for node in nodes {
        if node.parent_id() == Some(root) && node.name() == b"chosen" {
            assert!(chosen.replace(node).is_none(), "ambiguous test DTB");
        }
    }
    match chosen.and_then(|node| node.property(b"bootargs").unwrap()) {
        None | Some(b"\0") => Mode::Ordinary,
        Some(b"limen.runtime-terminal=direct\0") => Mode::Direct,
        Some(b"limen.runtime-terminal=nested\0") => Mode::Nested,
        Some(b"limen.runtime-terminal=local\0") => Mode::Local,
        Some(b"limen.runtime-terminal=local-nested\0") => Mode::LocalNested,
        Some(_) => panic!("unexpected runtime-terminal bootargs"),
    }
}

pub(super) fn check(boot: Boot<'_>) {
    let mode = mode(&boot);
    let old = controls();
    let local = matches!(mode, Mode::Local | Mode::LocalNested);
    if local {
        let extent = limen_runtime_terminal_panic.range();
        let image = boot.image();
        let boot_stack = boot.stack_range();
        assert!(extent.start >= image.start().get() as usize);
        assert!(extent.end <= image.end().get() as usize);
        assert!(extent.end <= boot_stack.start || boot_stack.end <= extent.start);
    }
    unsafe { if local { &LOCAL } else { &RUNTIME }.install() }.unwrap();
    let installed = controls();
    assert_ne!(installed.0, old.0);
    assert_ne!(installed.1, 0);
    assert!(installed.1.is_multiple_of(16));
    if mode == Mode::Direct {
        write("OBS runtime-terminal direct: installed vector, original normal stack available\n");
        unsafe { invalid_stack() };
    }
    if mode == Mode::Local {
        write("OBS runtime-terminal local: installed supervisor Panic material\n");
        unsafe { invalid_stack() };
    }
    NESTED.store(matches!(mode, Mode::Nested | Mode::LocalNested), Relaxed);
    // Pend the local SSIP in the test; the admitted native entry handles it.
    unsafe {
        asm!(
            "csrsi sie, 2",
            "csrsi sip, 2",
            "csrsi sstatus, 2",
            options(nostack)
        );
    }
    let start = now();
    while !CAPTURED.load(Relaxed) {
        assert!(now().wrapping_sub(start) < 30_000_000, "no actual capture");
        core::hint::spin_loop();
    }
    let pending: usize;
    unsafe {
        asm!(
            "csrci sstatus, 2",
            "csrci sie, 2",
            "csrr {}, sip",
            out(reg) pending,
            options(nostack)
        );
    }
    assert_eq!(
        mode,
        Mode::Ordinary,
        "a nested terminal fault must not return"
    );
    assert_eq!(controls(), installed);
    assert_eq!(pending & 2, 0);
    write("PASS runtime-terminal ordinary: actual capture, restored vector and scratch\n");
}

fn controls() -> (usize, usize) {
    let (vector, scratch);
    unsafe {
        asm!("csrr {}, stvec", "csrr {}, sscratch", out(reg) vector, out(reg) scratch, options(nostack));
    }
    (vector, scratch)
}

fn now() -> u64 {
    let time;
    unsafe { asm!("rdtime {}", out(reg) time, options(nostack, nomem)) };
    time
}
