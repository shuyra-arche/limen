//! Read-only census of the two EDU requesters controlled by virt's system IOMMU.
use limen_server::metal::{
    memory::access::treaty::register::RegisterWindow,
    platform::description::treaty::devicetree::Node,
};
use limen_treaty::model::InternalAddress;

/// The boot processor owns the GPEX host before opening the endpoint controls.
/// QEMU launches it with bypass-iommu=false, no NIC, hotplug or passthrough.
/// Count every function on bus 0, including extra functions of known devices.
/// A PCI-PCI bridge would introduce another bus and fails the inventory.
/// Outside this PCI scope, fw_cfg DMA remains idle, the virtio-mmio transports
/// have no backends and the IOMMU's own queue memory has a separate owner.
pub(super) fn check(host: Node<'_, '_>) {
    assert!(host.compatible(b"pci-host-ecam-generic").unwrap());
    assert_eq!(
        host.property(b"linux,pci-domain").unwrap(),
        Some(0_u32.to_be_bytes().as_slice())
    );
    let mut seen = [false; 3];
    for rid in 0..=u16::from(u8::MAX) {
        let ecam = host.pci_ecam_function(rid).unwrap();
        let mut cfg =
            unsafe { RegisterWindow::admit(ecam, InternalAddress::new(ecam.start().get())) }
                .unwrap();
        // Standard PCI identity, class and command reads have no side effects.
        let id = u32::from_le(unsafe { cfg.read_u32(0) }.unwrap());
        if id as u16 == u16::MAX {
            continue;
        }
        let index = match (rid, id) {
            (0, 0x0008_1b36) => 0,
            (0x30, 0x11e8_1234) => 1,
            (0x38, 0x11e8_1234) => 2,
            _ => panic!("unexpected PCI function {rid:#x}, identity {id:#x}"),
        };
        assert_eq!(unsafe { cfg.read_u8(0x0e) }.unwrap(), 0);
        let class = u32::from_le(unsafe { cfg.read_u32(8) }.unwrap()) >> 16;
        assert_eq!(class, if index == 0 { 0x0600 } else { 0x00ff });
        if index != 0 {
            assert_eq!(unsafe { cfg.read_u8(4) }.unwrap() & 4, 0);
            let route = host.pci_singleton_iommu_route(rid).unwrap().unwrap();
            assert_eq!(route.input, u32::from(rid));
            assert_eq!(route.mask, u16::MAX);
        }
        seen[index] = true;
    }
    assert_eq!(seen, [true; 3]);
}
