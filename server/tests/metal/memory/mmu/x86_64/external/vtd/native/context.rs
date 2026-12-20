//! Move the original q35 endpoint and enabled VT-d unit into an ordinary Nest.
use super::edu::{Endpoint, REQUESTER};
use crate::external_context;
use core::{mem::MaybeUninit, ptr};
use limen_server::basis::mapping::Qualification;
use metal::memory::access::treaty::command::CommandControl;
use metal::memory::mmu::external::usage::controller::source::Route;
use {
    limen_server::{
        basis::mapping::Error,
        cross::custody::external::{RequesterControl, RequesterSlot},
        entry::boot::Boot,
    },
    metal::boot::treaty as diagnostic,
    metal_x86_64::mmu::vtd::{Controller, State},
};

static QUALIFICATION: Qualification = Qualification::new();

static mut SOURCE: MaybeUninit<RequesterSlot> = MaybeUninit::uninit();
static mut DRIVER: MaybeUninit<external_context::Endpoint<Endpoint>> = MaybeUninit::uninit();

pub(super) fn check(boot: &Boot<'_>, controller: Controller<'static>, primary: Endpoint) {
    let unit = controller.unit();
    let registers = unit.registers();
    let root = controller.root().expect("installed original VT-d root");
    let format = controller.format39().unwrap();
    let acpi = boot.acpi().unwrap();
    let (function, endpoint) = primary.into_stopped(boot, REQUESTER);
    let ecam = function.physical();
    let driver = unsafe { &mut *(&raw mut DRIVER) }.write(external_context::Endpoint(endpoint));
    let original_driver = ptr::from_mut(driver).cast::<()>();
    use limen_server::cross::custody::external::{Provided, RootSlot};
    static mut NATIVE: MaybeUninit<Controller<'static>> = MaybeUninit::uninit();
    static mut ROOT: RootSlot<limen_server::basis::material::table::CellPage, Controller<'static>> =
        RootSlot::new();
    let original = unsafe { (&mut *(&raw mut NATIVE)).write(controller) };
    let controller = Provided::new(original);
    let root_slot = unsafe { &mut *(&raw mut ROOT) };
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

    external_context::check(boot, source, format, root_slot);

    let returned: &mut dyn CommandControl = source.detach_command().unwrap();
    assert_eq!(ptr::from_mut(returned).cast::<()>(), original_driver);
    assert!(returned.drained());
    let mut returned = source.reclaim::<Provided<Controller>>().unwrap();
    let controller = returned.controller.into_original();
    assert_eq!(
        core::ptr::from_mut(controller).addr(),
        (&raw mut NATIVE).addr()
    );
    assert_eq!(returned.function.physical(), ecam);
    assert!(!returned.function.enabled().unwrap());
    assert_eq!(controller.unit().registers(), registers);
    assert_eq!(controller.root(), Some(root));
    assert_eq!(controller.state(), State::Enabled);
    assert_eq!(controller.pending(), None);
    assert_eq!(controller.binding(REQUESTER), None);
    assert_eq!(controller.primary_fault().unwrap(), None);
    diagnostic::write(
        "PASS nest-vtd original-unit=1 requester-retired=1 ecam-stopped=1 driver-returned=1\n",
    );
}
