//! Validate the virt PCI aperture and configure an EDU memory BAR.
use limen_server::metal::memory::access::treaty::register::RegisterWindow;
use limen_server::metal::platform::description::treaty::devicetree::Node;
use limen_server::metal::platform::pci::{EcamBusMaster, Error, memory_decode::MemoryDecode};
use limen_treaty::model::{ByteLength, ExternalAddress, InternalAddress, PhysicalRange};

pub fn prepare(
    cfg: &mut RegisterWindow<'_>,
    host: Node<'_, '_>,
    requester: u16,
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
    if aperture_slot.is_some() {
        verify_withdrawal(cfg, host, requester, physical, order);
        // The endpoint is idle and the original read has returned. Restore
        // memory decode for the subsequent, separately owned EDU scenario.
        unsafe { cfg.write_u8(4, cmd | 2).unwrap() };
        order();
        assert_ne!(unsafe { cfg.read_u8(4).unwrap() } & 2, 0);
    }
    physical.start().get()
}

fn verify_withdrawal(
    cfg: &mut RegisterWindow<'_>,
    host: Node<'_, '_>,
    requester: u16,
    physical: PhysicalRange,
    order: fn(),
) {
    let source = unsafe { EcamBusMaster::admit(cfg.reborrow(), order) }
        .map_err(|(_, e)| e)
        .unwrap();
    let registers =
        unsafe { RegisterWindow::admit(physical, InternalAddress::new(physical.start().get())) }
            .unwrap();
    let decode = unsafe { MemoryDecode::admit(source, registers, host, requester) }
        .map_err(|(_, _, e)| e)
        .unwrap();
    assert!(matches!(decode.claim(2), Err(Error::Window)));
    let read = decode.claim(0).unwrap();
    assert!(matches!(decode.claim(0), Err(Error::Unavailable)));
    assert!(!decode.withdraw().unwrap());
    assert!(matches!(decode.claim(4), Err(Error::Unavailable)));
    // EDU's ID is a side-effect-free dword. It proves the original BAR
    // remains decoded after closure while the original reservation is live.
    assert_eq!(unsafe { read.read() }.unwrap() & 0xffff, 0xed);
    assert!(decode.withdraw().unwrap());
    assert!(matches!(decode.claim(0), Err(Error::Unavailable)));
    let (source, registers) = decode.into_windows().ok().unwrap();
    let (source, _, error) = unsafe { MemoryDecode::admit(source, registers, host, requester) }
        .err()
        .expect("old disabled decode");
    assert_eq!(error, Error::Function);
    let mut original = source.into_configuration();
    assert_eq!(unsafe { original.read_u8(4) }.unwrap() & 6, 0);
}
