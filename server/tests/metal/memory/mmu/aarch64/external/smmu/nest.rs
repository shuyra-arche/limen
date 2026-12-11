//! A Cell-backed Nest Context on the virt SMMUv3 and its original EDU stream.
use core::{arch::asm, mem::MaybeUninit, ptr};
use limen_server::basis::nest::Qualification;
use limen_server::metal::memory::access::treaty::command::CommandControl;
use limen_server::metal::memory::mmu::external::usage::controller::source::Route;
use limen_server::{
    basis::nest,
    cross::custody::external,
    entry::boot::Boot,
    metal::{
        memory::{
            access::treaty::register::RegisterWindow,
            mmu::external::smmu::{
                self, Binding, Controller, DeviceOrder, Sequence, Storage, directory::Entry,
                queue::Ring,
            },
        },
        platform::{
            boot::treaty as diagnostic, description::treaty::devicetree::Node, pci::EcamBusMaster,
        },
    },
};
use limen_treaty::model::{InternalAddress, PhysicalAddress, PhysicalRange};

use crate::external_context;
use limen_server::metal::memory::mmu::external::usage::TreeBinding;
#[path = "../../../../../../../verify/guest/pci/ecam.rs"]
#[allow(dead_code)]
mod pci;

#[repr(C, align(4096))]
struct Directory([Entry; 64]);
static QUALIFICATION: Qualification = Qualification::new();

static mut STREAMS: Directory = Directory([const { Entry::EMPTY }; 64]);
static mut RECORDS: [Option<Binding>; 1] = [None];
static mut SEQUENCE: Sequence = Sequence::FRESH;
static mut WINDOW: MaybeUninit<RegisterWindow<'static>> = MaybeUninit::uninit();
static mut COMMANDS: Ring = Ring::EMPTY;
static mut SLOT: MaybeUninit<external::RequesterSlot> = MaybeUninit::uninit();
static mut DRIVER: MaybeUninit<pci::edu::Edu> = MaybeUninit::uninit();

fn order() {
    unsafe { asm!("dsb sy", options(nostack, preserves_flags)) };
}
fn now() -> u64 {
    let ticks;
    unsafe { asm!("mrs {}, cntvct_el0", out(reg) ticks, options(nostack)) };
    ticks
}
fn window(range: PhysicalRange) -> RegisterWindow<'static> {
    // The AAVMF mapping retained at handoff identity maps the discovered MMIO.
    unsafe { RegisterWindow::admit(range, InternalAddress::new(range.start().get())) }.unwrap()
}
fn observe<T>(mut poll: impl FnMut() -> Result<T, smmu::Error>) -> T {
    for _ in 0..100_000 {
        match poll() {
            Ok(value) => return value,
            Err(smmu::Error::Busy) => core::hint::spin_loop(),
            Err(e) => panic!("SMMUv3: {e:?}"),
        }
    }
    panic!("SMMUv3 did not acknowledge")
}

fn census(host: Node<'_, '_>) -> EcamBusMaster<'static> {
    // ExitBootServices has ended the synchronous firmware disk accesses. Retain
    // its BME stop while the guest owns the SMMU. EDU is the only other endpoint.
    let mut boot_disk = None;
    let mut seen = [false; 3];
    for rid in 0..=u16::from(u8::MAX) {
        let mut cfg = window(host.pci_ecam_function(rid).unwrap());
        let id = u32::from_le(unsafe { cfg.read_u32(0) }.unwrap());
        if id as u16 == u16::MAX {
            continue;
        }
        let class = u32::from_le(unsafe { cfg.read_u32(8) }.unwrap()) >> 16;
        assert_eq!(unsafe { cfg.read_u8(0x0e) }.unwrap() & 0x7f, 0);
        let index = match (rid, id, class) {
            (0, 0x0008_1b36, 0x0600) => 0,
            (8, 0x1001_1af4, 0x0100) => {
                let mut disk = unsafe { EcamBusMaster::admit(cfg, order) }.ok().unwrap();
                disk.stop().unwrap();
                assert!(!disk.enabled().unwrap());
                boot_disk = Some(disk);
                1
            }
            (pci::RID, 0x11e8_1234, 0x00ff) => {
                let mut source = unsafe { EcamBusMaster::admit(cfg, order) }.ok().unwrap();
                source.stop().unwrap();
                assert!(!source.enabled().unwrap());
                2
            }
            _ => panic!("unqualified virt PCI function {rid:#x}: {id:#x}/{class:#x}"),
        };
        seen[index] = true;
    }
    assert_eq!(seen, [true; 3]);
    boot_disk.unwrap()
}

pub fn check(boot: Boot<'_>) {
    uefi_fixture::check_handoff(&boot, None);
    let tree = boot.device_tree_description().unwrap();
    let mut hosts = tree
        .nodes()
        .filter(|n| n.enabled().unwrap() && n.compatible(b"pci-host-ecam-generic").unwrap());
    let host = hosts.next().unwrap();
    assert!(hosts.next().is_none());
    let route = host.pci_singleton_iommu_route(pci::RID).unwrap().unwrap();
    let node = tree.node(route.controller).unwrap();
    assert_eq!(route.input, u32::from(pci::RID));
    for n in [host, node] {
        assert_eq!(n.property(b"dma-coherent").unwrap(), Some(&[][..]));
    }
    let range = smmu::registers(node).unwrap().unwrap();
    let mut boot_disk = census(host);
    let registers = unsafe { (&mut *(&raw mut WINDOW)).write(window(range)) };
    let directory = PhysicalAddress::new((&raw mut STREAMS).addr() as u64);
    let storage = Storage {
        entries: unsafe { &mut *(&raw mut STREAMS.0) },
        physical: directory,
        bindings: unsafe { &mut *(&raw mut RECORDS) },
        sequence: unsafe { &mut *(&raw mut SEQUENCE) },
    };
    let mut controller =
        unsafe { Controller::admit(registers, DeviceOrder::native(), storage) }.unwrap();
    let format = controller.format().unwrap();
    assert_eq!(
        controller.tree_context(format, directory.get(), route.input, 256),
        Err(smmu::Error::Rejected)
    );
    assert_eq!(
        controller.tree_context(format, directory.get(), 64, 0),
        Err(smmu::Error::Rejected)
    );
    unsafe { controller.begin_abort_bypass() }.unwrap();
    observe(|| controller.observe_abort());
    unsafe { controller.begin_install() }.unwrap();
    observe(|| controller.observe_install());
    let queue = PhysicalAddress::new((&raw mut COMMANDS).addr() as u64);
    unsafe { controller.open_queue(&mut *(&raw mut COMMANDS), queue) }.unwrap();
    let hz;
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) hz, options(nostack)) };
    let mut edu = pci::Edu::open(&tree, range, pci::RID, None, order, now, hz);
    assert!(edu.device.drained());
    edu.source.stop().unwrap();
    let config = edu.source.physical();
    let original = external::RequesterControl {
        controller,
        function: edu.source,
    };
    let (original, e) = unsafe {
        external::RequesterSlot::admit(
            &QUALIFICATION,
            Route::DeviceTree(&tree, host.id(), pci::RID + 8),
            original,
        )
    }
    .err()
    .unwrap();
    assert_eq!(e, nest::Error::Scope);
    let source = unsafe {
        (&mut *(&raw mut SLOT)).write(
            external::RequesterSlot::admit(
                &QUALIFICATION,
                Route::DeviceTree(&tree, host.id(), pci::RID),
                original,
            )
            .ok()
            .unwrap(),
        )
    };
    let driver = unsafe { (&mut *(&raw mut DRIVER)).write(edu.device) };
    unsafe { source.attach_command(driver) }.ok().unwrap();
    external_context::check(&boot, source, format);
    let driver = source.detach_command().unwrap();
    assert!(driver.drained());
    let external::RequesterControl {
        mut controller,
        mut function,
    } = source.reclaim::<smmu::Controller>().unwrap();
    assert_eq!(function.physical(), config);
    assert!(!function.enabled().unwrap());
    assert_eq!(controller.registers(), range);
    assert!(controller.binding(route.input).is_none());
    let (ring, returned) = observe(|| controller.shut_queue());
    assert_eq!(returned, queue);
    assert_eq!(ptr::from_ref(ring).addr() as u64, queue.get());
    unsafe { controller.begin_shut() }.unwrap();
    observe(|| controller.observe_shut());
    assert_eq!(controller.retained_table().unwrap().base, directory);
    assert!(!boot_disk.enabled().unwrap());
    diagnostic::write(
        "PASS nest-smmuv3 original-stream=1 edu-drained=1 bus-master-off=1 queue-returned=1 directory-stopped=1\n",
    );
}
