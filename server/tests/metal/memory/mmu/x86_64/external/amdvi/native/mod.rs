use limen_server::entry::boot;
use uefi_fixture as fixture;

#[path = "../../../../../../../../verify/guest/pci/q35.rs"]
mod edu;

mod scenario;

pub fn check(boot: boot::Boot<'_>) {
    fixture::check_handoff(&boot, None);
    scenario::check(
        boot.acpi()
            .unwrap()
            .ivhd()
            .expect("valid IVRS")
            .expect("AMD remapping hardware"),
    );
}
