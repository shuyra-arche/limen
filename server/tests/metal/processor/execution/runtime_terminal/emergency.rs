//! Keep the original two-hart image on its small startup stacks.
use limen_server::entry::boot::Boot;
use metal::{
    boot::treaty::write,
    processor::treaty::{LaunchRecord, PanicStack, RuntimeTrap, Sources, Stack},
};
use ownership::HOOK;

#[path = "ownership.rs"]
mod ownership;

#[unsafe(export_name = "LIMEN_TEST_PEER_STACK")]
static MINOR_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &ownership::PEER_LOCAL);
static FIRST: PanicStack = PanicStack::new();
static SECOND: PanicStack = PanicStack::new();
static MAJOR_RUNTIME: RuntimeTrap =
    RuntimeTrap::with_panic(HOOK.entry(), Sources::Software, &FIRST);
static DUPLICATE: RuntimeTrap = RuntimeTrap::with_panic(HOOK.entry(), Sources::Software, &FIRST);
static MINOR_RUNTIME: RuntimeTrap =
    RuntimeTrap::with_panic(HOOK.entry(), Sources::Software, &SECOND);

fn minor(hart: usize, expected: usize) -> ! {
    assert_eq!(hart, expected);
    assert_eq!(MINOR.stack_range(), MINOR_STACK.range());
    ownership::install_peer(&MINOR, &MINOR_RUNTIME, Some(&DUPLICATE));
    ownership::peer_round(hart)
}

pub(super) fn check(boot: Boot<'_>) {
    assert_eq!(boot.stack_range().len(), 32 * 1024);
    let first = FIRST.range();
    let second = SECOND.range();
    assert!(first.end <= second.start || second.end <= first.start);

    let peer = ownership::peer_id(&boot);
    if ownership::start(
        &boot,
        b"limen.runtime-panic-ownership=race\0",
        &MAJOR_RUNTIME,
        &MINOR,
        minor,
        peer,
    ) {
        write("OBS runtime-terminal Emergency contention: both Runtime vectors installed\n");
        ownership::contend();
    }
    write(
        "PASS runtime-panic-ownership: real duplicate refused; both independent runtimes returned\n",
    );
}
