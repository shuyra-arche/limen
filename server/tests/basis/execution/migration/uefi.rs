//! UEFI admission for the cross-processor migration test.

use limen_server::entry::boot::Boot;
use uefi::Status;
use uefi_fixture as fixture;

pub fn prepare() -> Result<(), Status> {
    #[cfg(target_arch = "x86_64")]
    fixture::q35::prepare_minor()?;
    Ok(())
}

pub fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    let view = fixture::check_handoff(&boot, Some(&super::MINOR));
    let target = fixture::target();
    let startup = fixture::inspect(&boot, &view);
    super::run(
        boot,
        target,
        startup,
        fixture::check_minor,
        |startup| fixture::inspect_started(startup, target),
        complete,
    )
}
