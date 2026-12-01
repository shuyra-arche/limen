//! Validate the virt PCI aperture and configure an EDU memory BAR.
use limen_server::metal::memory::access::treaty::device::DeviceWindow;
use limen_server::metal::platform::description::treaty::devicetree::Node;
use limen_treaty::model::{ByteLength, ExternalAddress};

pub fn prepare(
    cfg: &mut DeviceWindow<'_>,
    host: Node<'_, '_>,
    aperture_slot: Option<u8>,
    order: fn(),
) -> u64 {
    assert_eq!(unsafe { cfg.read_u32(0) }.unwrap(), 0x11e8_1234);
    let saved = unsafe { cfg.read_u32(0x10) }.unwrap();
    assert_eq!(saved & 15, 0);
    let window = host.pci_memory_window().unwrap();
    assert_eq!(window.host(), host.id());
    let base = window.bus().start().get();
    let bar = if let Some(slot) = aperture_slot {
        // OpenSBI leaves each endpoint disabled and its 1 MiB BAR
        // unassigned. This fixture exclusively owns the 32-bit aperture.
        assert_eq!(saved, 0);
        assert_eq!(unsafe { cfg.read_u8(4) }.unwrap() & 6, 0);
        base + (u64::from(slot) << 20)
    } else {
        u64::from(saved)
    };
    assert!(bar != 0 && bar.is_multiple_of(1 << 20));
    let bus = ExternalAddress::new(bar)
        .range(ByteLength::new(1 << 20))
        .unwrap();
    let physical = window.resolve(bus).unwrap();
    assert!(physical.start().get().is_multiple_of(1 << 20));
    assert_eq!(window.locate(physical).unwrap(), bus);
    if aperture_slot.is_some() {
        unsafe { cfg.write_u32(0x10, bar as u32).unwrap() };
        order();
        assert_eq!(unsafe { cfg.read_u32(0x10) }.unwrap(), bar as u32);
    }
    let cmd = unsafe { cfg.read_u8(4).unwrap() };
    unsafe { cfg.write_u8(4, cmd | 2).unwrap() };
    order();
    assert_ne!(unsafe { cfg.read_u8(4).unwrap() } & 2, 0);
    physical.start().get()
}
