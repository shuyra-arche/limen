//! Only this image transfers off a full Boot stack before terminal contention.
use core::{mem::MaybeUninit, ops::Range};
use limen_server::entry::boot::Boot;
use metal::{
    boot::treaty::write,
    processor::treaty::{Dispatchers, RuntimeEntry, Stack, arm_secondary, stack},
};

#[path = "ownership.rs"]
mod ownership;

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

#[unsafe(export_name = "LIMEN_TEST_DISPATCHER_STACK")]
static mut DISPATCHER: Stack<{ stack::DISPATCHER }> = Stack::new();

struct Handoff {
    boot: Range<usize>,
    resident: Range<usize>,
    contend: bool,
}

pub(super) fn check(boot: Boot<'_>) {
    static mut SET: Dispatchers<(), 1> = Dispatchers::new();
    static mut ENTRY: MaybeUninit<RuntimeEntry<Handoff>> = MaybeUninit::uninit();
    let contend = ownership::install(&boot, b"limen.runtime-secondary=race\0");
    let boot = boot.stack_range();
    assert_eq!(boot.len(), stack::BOOT);
    // Only the original hart supplies this stack. Save numeric ranges in
    // permanent storage before abandoning the boot frames.
    unsafe {
        let dispatcher = &mut *(&raw mut DISPATCHER);
        let resident = dispatcher.range();
        assert!(resident.end <= boot.start || boot.end <= resident.start);
        let set = &mut *(&raw mut SET);
        set.supply(0, dispatcher).ok().unwrap();
        let entry = (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
            arm,
            Handoff {
                boot,
                resident,
                contend,
            },
        ));
        set.bind().run(entry).unwrap()
    }
}

fn arm(handoff: &'static Handoff) -> ! {
    let sp = ownership::sp();
    assert!(handoff.resident.contains(&sp));
    assert!(!handoff.boot.contains(&sp));
    // Both harts retain the same Bare image. Only the original Major tries
    // to arm the vacated stack, with the peer held out of contention.
    assert!(unsafe { arm_secondary(handoff.boot.clone()) });
    assert!(!unsafe { arm_secondary(handoff.boot.clone()) });
    if handoff.contend {
        write("OBS runtime-terminal Secondary contention: original boot stack armed\n");
        ownership::contend();
    }
    write("PASS runtime-secondary: original boot stack armed once on resident dispatcher\n");
    guest::finish()
}
