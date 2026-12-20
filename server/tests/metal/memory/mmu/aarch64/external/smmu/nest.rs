//! A Cell-backed Nest Context on the virt SMMUv3 and its original EDU stream.
use core::{arch::asm, mem::MaybeUninit, ptr};
use limen_server::basis::{mapping::Qualification, material::table::CellPage};
use metal::memory::access::treaty::command::CommandControl;
use metal::memory::mmu::external::usage::controller::source::Route;
use metal::model::{InternalAddress, PhysicalAddress, PhysicalRange};
use {
    limen_server::{basis::mapping, cross::custody::external, entry::boot::Boot},
    metal::{
        boot::treaty as diagnostic, description::treaty::devicetree::Node,
        memory::access::treaty::register::RegisterWindow, pci::EcamBusMaster,
    },
    metal_aarch64::mmu::smmu::{
        self, Binding, Controller, DeviceOrder, Sequence, Storage, directory::Entry, queue::Ring,
    },
};

use crate::external_context;
use limen_server::utils::sync::treaty::TurnMode::Fast;
use metal::memory::mmu::external::usage::TreeBinding;
#[path = "provided.rs"]
mod provided;
use provided::Provider;
#[path = "../../../../../../../../verify/image/guest/pci/ecam.rs"]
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
static mut DRIVER: MaybeUninit<external_context::Endpoint<pci::edu::Edu>> = MaybeUninit::uninit();
static mut PROVIDED_CONTROLLER: MaybeUninit<Provider<true>> = MaybeUninit::uninit();
static mut PROVIDED_ROOT: external::RootSlot<CellPage, Provider<true>> = external::RootSlot::new();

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

pub fn check<const PROVIDED: bool>(boot: Boot<'_>) {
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
    if PROVIDED {
        let original = unsafe {
            (&mut *(&raw mut PROVIDED_CONTROLLER)).write(Provider {
                controller,
                lost_acknowledgement: false,
                withdrawals: 0,
                lost_withdrawal: None,
            })
        };
        let original_pointer = ptr::from_ref(original).addr();
        let source = admit(&tree, host, external::Provided::new(original), edu.source);
        let driver =
            unsafe { (&mut *(&raw mut DRIVER)).write(external_context::Endpoint(edu.device)) };
        unsafe { source.attach_command(driver) }.ok().unwrap();
        let root_pointer = (&raw mut PROVIDED_ROOT).addr();
        let mut root_store = Some(unsafe { &mut *(&raw mut PROVIDED_ROOT) });
        let owner = external_context::check_via(
            &boot,
            source,
            format,
            Some(mapping::Error::External(
                metal::memory::mmu::external::usage::Error::Provider(
                    smmu::Error::Unconfirmed as u32,
                ),
            )),
            |nest, management, root, initial, rights| {
                let slot = root_store.take().expect("original root supply");
                let root_id = root.id();
                match unsafe {
                    external::attach_provided(nest, management, root, slot, initial, rights, Fast)
                } {
                    Ok((owner, grant, revoker)) => {
                        let owner = owner
                            .reclaim_root_slot::<Provider<true>>()
                            .err()
                            .expect("live root slot remains held");
                        assert_eq!(
                            owner.observe_deck(owner.deck()).unwrap().root,
                            Some(root_id)
                        );
                        Ok((owner, grant, revoker))
                    }
                    Err(((root, slot), error)) => {
                        assert_eq!(root.id(), root_id);
                        assert_eq!(ptr::from_ref(slot).addr(), root_pointer);
                        root_store = Some(slot);
                        Err((root, error))
                    }
                }
            },
        );
        let owner = owner
            .reclaim_root_slot::<Provider<false>>()
            .err()
            .expect("wrong root slot type");
        let root_slot = owner
            .reclaim_root_slot::<Provider<true>>()
            .ok()
            .expect("original root slot");
        assert_eq!(ptr::from_ref(root_slot).addr(), root_pointer);
        assert!(source.detach_command().unwrap().drained());
        assert!(matches!(
            source.reclaim::<external::Provided<Provider<false>>>(),
            Err(mapping::Error::Scope)
        ));
        let original = source
            .reclaim::<external::Provided<Provider<true>>>()
            .unwrap();
        let controller = original.controller.into_original();
        assert_eq!(ptr::from_ref(controller).addr(), original_pointer);
        assert!(controller.lost_acknowledgement);
        assert_eq!(controller.withdrawals, 2);
        assert!(controller.lost_withdrawal.is_none());
        diagnostic::write("PASS provided-smmuv3 withdrawal-recovered=1 withdrawals=2\n");
        finish(
            &mut controller.controller,
            original.function,
            config,
            range,
            route.input,
            queue,
            directory,
        );
        diagnostic::write(
            "PASS provided-smmuv3 wrong-provider=1 pending-effect=1 root-slot-returned=1 original-control=1\n",
        );
    } else {
        use limen_server::cross::custody::external::{Provided, RootSlot};
        static mut NATIVE: MaybeUninit<Controller<'static>> = MaybeUninit::uninit();
        static mut ROOT: RootSlot<
            limen_server::basis::material::table::CellPage,
            Controller<'static>,
        > = RootSlot::new();
        let original = unsafe { (&mut *(&raw mut NATIVE)).write(controller) };
        let controller = Provided::new(original);
        let root_slot = unsafe { &mut *(&raw mut ROOT) };
        let source = admit(&tree, host, controller, edu.source);
        let driver =
            unsafe { (&mut *(&raw mut DRIVER)).write(external_context::Endpoint(edu.device)) };
        unsafe { source.attach_command(driver) }.ok().unwrap();
        external_context::check(&boot, source, format, root_slot);
        assert!(source.detach_command().unwrap().drained());
        let original = source.reclaim::<Provided<Controller>>().unwrap();
        let controller = original.controller.into_original();
        assert_eq!(ptr::from_mut(controller).addr(), (&raw mut NATIVE).addr());
        finish(
            controller,
            original.function,
            config,
            range,
            route.input,
            queue,
            directory,
        );
    }
    assert!(!boot_disk.enabled().unwrap());
    diagnostic::write(
        "PASS nest-smmuv3 original-stream=1 edu-drained=1 bus-master-off=1 queue-returned=1 directory-stopped=1\n",
    );
}

fn admit<C: metal::memory::mmu::external::usage::controller::source::SourceProvider>(
    tree: &metal::description::treaty::devicetree::DeviceTree<'_>,
    host: Node<'_, '_>,
    controller: C,
    function: EcamBusMaster<'static>,
) -> &'static external::RequesterSlot {
    let original = external::RequesterControl {
        controller,
        function,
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
    assert_eq!(e, mapping::Error::Scope);
    unsafe {
        (&mut *(&raw mut SLOT)).write(
            external::RequesterSlot::admit(
                &QUALIFICATION,
                Route::DeviceTree(&tree, host.id(), pci::RID),
                original,
            )
            .ok()
            .unwrap(),
        )
    }
}

fn finish(
    controller: &mut Controller<'_>,
    mut function: EcamBusMaster<'static>,
    config: PhysicalRange,
    range: PhysicalRange,
    input: u32,
    queue: PhysicalAddress,
    directory: PhysicalAddress,
) {
    assert_eq!(function.physical(), config);
    assert!(!function.enabled().unwrap());
    assert_eq!(controller.registers(), range);
    assert!(controller.binding(input).is_none());
    let (ring, returned) = observe(|| controller.shut_queue());
    assert_eq!(returned, queue);
    assert_eq!(ptr::from_ref(ring).addr() as u64, queue.get());
    unsafe { controller.begin_shut() }.unwrap();
    observe(|| controller.observe_shut());
    assert_eq!(controller.retained_table().unwrap().base, directory);
}
