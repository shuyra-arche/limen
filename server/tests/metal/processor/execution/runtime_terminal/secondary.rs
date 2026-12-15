//! The Major vacates Boot. The peer launches and dispatches on one stack.
use core::{mem::MaybeUninit, ops::Range, ptr};
use limen_server::entry::boot::Boot;
use metal::{
    boot::treaty::write,
    processor::treaty::{
        DispatchError, DispatchSet, Dispatchers, LaunchRecord, ProcessorId, RuntimeEntry,
        RuntimeTrap, Sources, Stack, arm_secondary, stack, try_current_processor,
    },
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

#[unsafe(export_name = "LIMEN_TEST_PEER_STACK")]
static PEER_STACK: Stack<{ stack::DISPATCHER }> = Stack::new();
#[unsafe(export_name = "LIMEN_TEST_DISPATCHER_PANIC")]
static mut PANIC: [Stack<{ stack::PANIC }>; 2] = [const { Stack::new() }; 2];

static LAUNCH: LaunchRecord = LaunchRecord::new(&PEER_STACK, &ownership::PEER_LOCAL);
static MAJOR_RUNTIME: RuntimeTrap = RuntimeTrap::new(ownership::HOOK.entry(), Sources::Software);
static PEER_RUNTIME: RuntimeTrap = RuntimeTrap::new(ownership::HOOK.entry(), Sources::Software);

struct Peer {
    set: DispatchSet<()>,
    id: ProcessorId,
}

static mut PEER_ENTRY: MaybeUninit<RuntimeEntry<Peer>> = MaybeUninit::uninit();

struct Handoff {
    set: &'static DispatchSet<()>,
    major: ProcessorId,
    boot: Range<usize>,
    resident: Range<usize>,
    contend: bool,
}

pub(super) fn check(boot: Boot<'_>) {
    static mut SET: Dispatchers<(), 2> = Dispatchers::new();
    static mut ENTRY: MaybeUninit<RuntimeEntry<Handoff>> = MaybeUninit::uninit();
    let major = try_current_processor().unwrap();
    assert_eq!(major.get(), boot.processor());
    let id = ProcessorId::new(ownership::peer_id(&boot));
    let initial = boot.stack_range();
    assert_eq!(initial.len(), stack::BOOT);
    // The Major supplies both slots once before wake. The peer's only
    // Dispatcher extent comes from its original, still idle launch record.
    let (peer, resident) = unsafe {
        let dispatcher = &mut *(&raw mut DISPATCHER);
        let resident = dispatcher.range();
        assert!(resident.end <= initial.start || initial.end <= resident.start);
        let set = &mut *(&raw mut SET);
        set.supply(0, dispatcher).ok().unwrap();
        for (index, panic) in (&mut *(&raw mut PANIC)).iter_mut().enumerate() {
            set.supply_panic(index, panic).ok().unwrap();
        }
        assert!(set.supply_minor(1, &LAUNCH));
        assert!(set.prepare_runtime(major));
        let input = Peer {
            set: set.bind(),
            id,
        };
        let peer: &'static RuntimeEntry<Peer> =
            (&mut *(&raw mut PEER_ENTRY)).write(RuntimeEntry::new(arrive, input));
        (peer, resident)
    };
    let contend = ownership::start(
        &boot,
        b"limen.runtime-secondary=race\0",
        &MAJOR_RUNTIME,
        &LAUNCH,
        minor,
        ptr::from_ref(peer).addr(),
    );
    // The peer has acknowledged its resident entry. No borrowed boot frame
    // survives this nonreturning transfer to slot zero.
    let set = &peer.input().set;
    unsafe {
        let entry = (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
            arm,
            Handoff {
                set,
                major,
                boot: initial,
                resident,
                contend,
            },
        ));
        set.run(entry).unwrap()
    }
}

fn minor(hart: usize, argument: usize) -> ! {
    // The original launch publishes this permanent entry before wake.
    // Compare the supplied argument with its address before using the input.
    let entry = unsafe { (&*(&raw const PEER_ENTRY)).assume_init_ref() };
    assert_eq!(argument, ptr::from_ref(entry).addr());
    let peer = entry.input();
    assert_eq!(hart, peer.id.get());
    assert_eq!(try_current_processor(), Some(peer.id));
    assert_eq!(LAUNCH.stack_range(), PEER_STACK.range());
    ownership::install_peer(&LAUNCH, &PEER_RUNTIME, None);
    assert_eq!(
        peer.set.resident_processor(),
        Err(DispatchError::Unsupported)
    );
    // The native transfer resets SP on this same stack. Only the static
    // entry and the original dispatch set are needed after handoff.
    unsafe { peer.set.run(entry) }.unwrap()
}

fn arrive(peer: &'static Peer) -> ! {
    assert_eq!(peer.set.resident_processor().unwrap(), peer.id);
    let resident = peer.set.resident_stack_range().unwrap();
    assert_eq!(resident, LAUNCH.stack_range());
    assert!(resident.contains(&ownership::sp()));
    ownership::peer_round(peer.id.get())
}

fn arm(handoff: &'static Handoff) -> ! {
    assert_eq!(handoff.set.resident_processor().unwrap(), handoff.major);
    assert_eq!(
        handoff.set.resident_stack_range().unwrap(),
        handoff.resident
    );
    let sp = ownership::sp();
    assert!(handoff.resident.contains(&sp));
    assert!(!handoff.boot.contains(&sp));
    // Both harts retain the same Bare image. Only the original Major tries
    // to arm the vacated stack, with the peer held out of contention.
    assert!(unsafe { arm_secondary(handoff.boot.clone()) });
    assert!(!unsafe { arm_secondary(handoff.boot.clone()) });
    if handoff.contend {
        write(
            "OBS runtime-terminal Secondary contention: both dispatchers resident, original boot stack armed\n",
        );
        ownership::contend();
    }
    write("PASS runtime-secondary: both dispatchers resident, original boot stack armed once\n");
    guest::finish()
}
