//! Move the original q35 endpoint and enabled VT-d unit into an ordinary Nest.
use super::edu::{Endpoint, REQUESTER};
use crate::external_context;
use core::{mem::MaybeUninit, ptr};
use limen_server::basis::nest::Qualification;
use limen_server::metal::memory::access::treaty::command::CommandControl;
use limen_server::metal::memory::mmu::external::usage::controller::source::Route;
use limen_server::{
    basis::nest::Error,
    cross::custody::external::{RequesterControl, RequesterSlot},
    entry::boot::Boot,
    metal::{
        memory::mmu::external::vtd::{Controller, State},
        platform::boot::treaty as diagnostic,
    },
};

static QUALIFICATION: Qualification = Qualification::new();

static mut SOURCE: MaybeUninit<RequesterSlot> = MaybeUninit::uninit();
static mut DRIVER: MaybeUninit<Endpoint> = MaybeUninit::uninit();

pub(super) fn check(boot: &Boot<'_>, controller: Controller<'static>, primary: Endpoint) {
    let unit = controller.unit();
    let registers = unit.registers();
    let root = controller.root().expect("installed original VT-d root");
    let format = controller.format39().unwrap();
    let acpi = boot.acpi().unwrap();
    let (function, endpoint) = primary.into_stopped(boot, REQUESTER);
    let ecam = function.physical();
    let driver = unsafe { &mut *(&raw mut DRIVER) }.write(endpoint);
    let original_driver = ptr::from_mut(driver).cast::<()>();
    let control = RequesterControl {
        controller,
        function,
    };
    // The guest admits just these two distinct root endpoints. Their commands
    // have drained, both BME bits are clear and both directory slots are empty.
    // A different PCI segment cannot consume these same controls.
    let (control, error) =
        unsafe { RequesterSlot::admit(&QUALIFICATION, Route::Acpi(acpi, 1, REQUESTER), control) }
            .err()
            .expect("wrong PCI segment rejected");
    assert_eq!(error, Error::Scope);
    let (control, error) =
        unsafe { RequesterSlot::admit(&QUALIFICATION, Route::Acpi(acpi, 0, 7 << 3), control) }
            .err()
            .expect("the peer ECAM page cannot name this endpoint");
    assert_eq!(error, Error::Scope);
    let source =
        unsafe { RequesterSlot::admit(&QUALIFICATION, Route::Acpi(acpi, 0, REQUESTER), control) }
            .map_err(|(_, error)| error)
            .unwrap();
    let source = unsafe { &mut *(&raw mut SOURCE) }.write(source);
    source
        .recheck_topology(Route::Acpi(acpi, 0, REQUESTER))
        .unwrap();
    unsafe { source.attach_command(driver) }
        .map_err(|(_, error)| error)
        .unwrap();

    external_context::check(boot, source, format);

    let returned: &mut dyn CommandControl = source.detach_command().unwrap();
    assert_eq!(ptr::from_mut(returned).cast::<()>(), original_driver);
    assert!(returned.drained());
    let mut returned = source.reclaim::<Controller>().unwrap();
    assert_eq!(returned.function.physical(), ecam);
    assert!(!returned.function.enabled().unwrap());
    assert_eq!(returned.controller.unit().registers(), registers);
    assert_eq!(returned.controller.root(), Some(root));
    assert_eq!(returned.controller.state(), State::Enabled);
    assert_eq!(returned.controller.pending(), None);
    assert_eq!(returned.controller.binding(REQUESTER), None);
    assert_eq!(returned.controller.primary_fault().unwrap(), None);
    diagnostic::write(
        "PASS nest-vtd original-unit=1 requester-retired=1 ecam-stopped=1 driver-returned=1\n",
    );
}
