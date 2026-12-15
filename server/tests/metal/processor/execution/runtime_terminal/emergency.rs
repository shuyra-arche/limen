//! Keep the original two-hart image on its small startup stacks.
use limen_server::entry::boot::Boot;
use metal::boot::treaty::write;

#[path = "ownership.rs"]
mod ownership;

pub(super) fn check(boot: Boot<'_>) {
    assert_eq!(boot.stack_range().len(), 32 * 1024);
    if ownership::install(&boot, b"limen.runtime-panic-ownership=race\0") {
        write("OBS runtime-terminal Emergency contention: both Runtime vectors installed\n");
        ownership::contend();
    }
    write(
        "PASS runtime-panic-ownership: real duplicate refused; both independent runtimes returned\n",
    );
}
