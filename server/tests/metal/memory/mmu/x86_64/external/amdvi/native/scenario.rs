//! One stopped EDU function, one IVHD and a resident single-level table.

use limen_server::basis::mapping::Qualification;
use metal::boot::treaty as boot_diagnostic;
use metal::memory::mmu::external::usage::controller::source::Route;
#[path = "../../../../external/binding.rs"]
mod binding;

use super::edu::{self, Endpoint, REQUESTER};
use core::{arch::x86_64::_mm_mfence, mem::MaybeUninit};
use limen_server::{
    cross::custody::external::{RequesterControl, RequesterSlot},
    entry::boot::Boot,
};
use metal::model::{InternalAddress, PhysicalAddress};
use {
    metal::memory::{
        access::treaty::register::RegisterWindow,
        mmu::treaty::{BindingControl, BindingProgress, BindingRejection},
    },
    metal_x86_64::mmu::amdvi::{
        Controller, Error, Storage,
        binding::{Admissions, Binding, Context},
        directory::Table,
        queue::{Completion, Queue},
        translation::Format,
    },
};

#[repr(C, align(4096))]
struct Page([u64; 512]);
static QUALIFICATION: Qualification = Qualification::new();

static mut DEVICES: Table = Table::DENIED;
static mut COMMANDS: Queue = Queue::EMPTY;
static mut COMPLETION: Completion = Completion::zeroed();
static mut BINDINGS: [Option<Binding>; 2] = [None; 2];
static mut PAGES: Page = Page([0; 512]);
static mut PAYLOAD: Page = Page([0; 512]);

fn pin<T>(p: *mut T) -> PhysicalAddress {
    PhysicalAddress::new(p.addr() as u64)
}

fn settle(controller: &mut Controller<'_>, mut result: Result<(), Error>) {
    for _ in 0..100_000 {
        match result {
            Ok(()) => return,
            Err(Error::Pending) => result = controller.poll(),
            Err(error) => panic!("AMD-Vi command: {error:?}"),
        }
    }
    panic!("AMD-Vi command timed out");
}

pub(super) fn check(boot: Boot<'_>) {
    static mut SELECTIONS: [u8; 256] = [0; 256];
    static mut WINDOW: MaybeUninit<RegisterWindow<'static>> = MaybeUninit::uninit();
    static mut ADMISSIONS: MaybeUninit<Admissions> = MaybeUninit::uninit();
    let unit = boot.acpi().unwrap().ivhd().unwrap().unwrap();
    // The trusted image enters once and preserves the original IVHD selection
    // bytes and controller material through all binding and Nest retirements.
    let unit = unit
        .retain_in(unsafe { &mut *(&raw mut SELECTIONS) })
        .unwrap();
    assert!(unit.segment() == 0 && unit.selects(REQUESTER));
    let capability = edu::config(unit.device(), unit.capability());
    assert_eq!(capability & 0xff, 0x0f);
    let low = edu::config(unit.device(), unit.capability() + 4);
    let high = edu::config(unit.device(), unit.capability() + 8);
    let base = u64::from(low & !0x3fff) | (u64::from(high) << 32);
    assert_eq!(base, unit.registers().start().get());
    let window = unsafe {
        (&mut *(&raw mut WINDOW))
            .write(RegisterWindow::admit(unit.registers(), InternalAddress::new(base)).unwrap())
    };
    let mut endpoint = Endpoint::open();
    let data = (&raw mut PAYLOAD).cast::<u32>();
    let address = u32::try_from(data.addr()).unwrap();
    const PATTERN: u32 = 0xa316_5b92;
    const IOVA: u32 = 0x10_0000;
    assert_ne!(address, IOVA);
    unsafe {
        data.write_volatile(PATTERN);
        _mm_mfence();
        endpoint.read_from_ram(address);
        data.write_volatile(!PATTERN);
        _mm_mfence();
        endpoint.write_to_ram(address);
        assert_eq!(data.read_volatile(), PATTERN);
    }
    let (devices, commands, completion) =
        (&raw mut DEVICES, &raw mut COMMANDS, &raw mut COMPLETION);
    let storage = unsafe {
        Storage {
            table: (&mut *devices, pin(devices)),
            queue: (&mut *commands, pin(commands)),
            completion: (&mut *completion, pin(completion)),
        }
    };
    // The fixture owns just this physical unit through guest shutdown.
    let admissions = unsafe { (&mut *(&raw mut ADMISSIONS)).write(Admissions::new(unit)) };
    let mut controller =
        unsafe { Controller::admit(unit, window, storage, &mut *(&raw mut BINDINGS), admissions) }
            .unwrap();
    let result = controller.install_blocked();
    settle(&mut controller, result);
    unsafe {
        data.write_volatile(!PATTERN);
        _mm_mfence();
        endpoint.write_to_ram(address);
        assert_eq!(data.read_volatile(), !PATTERN);
    }
    let root = &raw mut PAGES;
    let format = Format::new(1).unwrap();
    unsafe {
        root.cast::<u64>()
            .add((IOVA >> 12) as usize)
            .write(format.read_write_leaf(pin(data)).unwrap());
    }
    let context = Context {
        requester: REQUESTER,
        root: pin(root),
        domain: 1,
        levels: 1,
    };
    let binding = unsafe { binding::bind(&mut controller, context) };
    assert_eq!(controller.binding(REQUESTER), Some(binding));
    assert_eq!(binding.context(), context);
    unsafe {
        endpoint.write_to_ram(IOVA);
        assert_eq!(data.read_volatile(), PATTERN);
    }
    let ticket = unsafe {
        binding::retire(&mut controller, binding, |controller| {
            assert_eq!(controller.binding(REQUESTER), None);
        })
    };
    assert_eq!(controller.binding(REQUESTER), None);
    unsafe {
        data.write_volatile(!PATTERN);
        _mm_mfence();
        endpoint.write_to_ram(IOVA);
        assert_eq!(data.read_volatile(), !PATTERN);
    }
    let rebound = unsafe { binding::bind(&mut controller, context) };
    assert_ne!(binding, rebound);
    assert!(matches!(
        unsafe { controller.begin_retirement(binding) },
        Err(BindingRejection::Rejected(Error::Stale))
    ));
    assert_eq!(controller.binding(REQUESTER), Some(rebound));
    unsafe {
        endpoint.write_to_ram(IOVA);
        assert_eq!(data.read_volatile(), PATTERN);
    }
    unsafe {
        binding::retire(&mut controller, rebound, |controller| {
            assert_eq!(controller.observe_change(ticket), BindingProgress::Stale);
        });
    }
    nest(&boot, unit, controller, endpoint);
    boot_diagnostic::write(
        "PASS amdvi-dma requester=00:06.0 denied=1 translated=1 unbound=1 stale-rejected=1\n",
    );
}

fn nest(
    boot: &Boot<'_>,
    unit: metal::description::treaty::acpi::Ivhd<'_>,
    controller: Controller<'static>,
    endpoint: Endpoint,
) {
    static mut SLOT: MaybeUninit<RequesterSlot> = MaybeUninit::uninit();
    static mut DRIVER: MaybeUninit<crate::external_context::Endpoint<Endpoint>> =
        MaybeUninit::uninit();
    let (function, driver) = endpoint.into_stopped(boot, REQUESTER);
    let acpi = boot.acpi().unwrap();
    let ecam = acpi.pci_ecam_function(0, REQUESTER).unwrap().unwrap();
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
    // The same original gate cannot represent a different PCI segment.
    let (control, error) =
        unsafe { RequesterSlot::admit(&QUALIFICATION, Route::Acpi(acpi, 1, REQUESTER), control) }
            .err()
            .expect("foreign segment rejected");
    assert_eq!(error, limen_server::basis::mapping::Error::Scope);
    // All raw commands above have completed. This physical endpoint and IVHD
    // stay exclusively with their resident slot while the Nest is using them.
    let slot =
        unsafe { RequesterSlot::admit(&QUALIFICATION, Route::Acpi(acpi, 0, REQUESTER), control) }
            .map_err(|(_, error)| error)
            .unwrap();
    let slot = unsafe { (&mut *(&raw mut SLOT)).write(slot) };
    let driver =
        unsafe { (&mut *(&raw mut DRIVER)).write(crate::external_context::Endpoint(driver)) };
    let original_driver = core::ptr::from_mut(driver).addr();
    unsafe { slot.attach_command(driver) }
        .map_err(|(_, error)| error)
        .unwrap();
    crate::external_context::check(boot, slot, Format::new(1).unwrap(), root_slot);
    let driver = slot.detach_command().unwrap();
    assert_eq!(core::ptr::from_mut(driver).addr(), original_driver);
    assert!(driver.drained());
    let mut returned = slot.reclaim::<Provided<Controller>>().unwrap();
    let controller = returned.controller.into_original();
    assert_eq!(
        core::ptr::from_mut(controller).addr(),
        (&raw mut NATIVE).addr()
    );
    assert!(controller.matches(unit));
    assert_eq!(controller.binding(REQUESTER), None);
    assert_eq!(returned.function.physical(), ecam);
    assert!(!returned.function.enabled().unwrap());
    boot_diagnostic::write(
        "PASS amdvi-nest source=ivhd root-levels=1 unbound=1 stopped=1 original=1\n",
    );
}
