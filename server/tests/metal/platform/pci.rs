use super::{EcamBusMaster, Error};
use crate::metal::memory::access::treaty::register::RegisterMapping;
use core::cell::UnsafeCell;
use limen_treaty::model::{ByteLength, InternalAddress, PhysicalAddress};

#[repr(align(4096))]
struct Page(UnsafeCell<[u8; 4096]>);

impl Page {
    fn endpoint() -> Self {
        let mut raw = [0; 4096];
        raw[..4].copy_from_slice(&0x11e8_1234u32.to_le_bytes());
        raw[4..8].copy_from_slice(&[0x47, 0x40, 0xf8, 0xa2]);
        Self(UnsafeCell::new(raw))
    }

    fn mapping(&self, base: u64, length: u64) -> RegisterMapping<&Self> {
        let extent = PhysicalAddress::new(base)
            .range(ByteLength::new(length))
            .unwrap();
        let cpu = InternalAddress::new(self.0.get().addr() as u64);
        unsafe { RegisterMapping::admit(extent, cpu, self) }
            .map_err(|(_, error)| error)
            .unwrap()
    }
}

#[test]
fn bus_master_preserves_other_command_and_status_bits_and_retains_uncertain_control() {
    let page = Page::endpoint();
    let mut mapping = page.mapping(0x8000, 4096);
    let mut gate = unsafe { EcamBusMaster::admit(mapping.window(), || {}) }
        .map_err(|(_, e)| e)
        .unwrap();
    assert_eq!(gate.enabled(), Ok(true));
    gate.stop().unwrap();
    gate.stop().unwrap();
    assert_eq!(gate.enabled(), Ok(false));
    let regs = page.0.get().cast::<u8>();
    assert_eq!(
        unsafe { regs.add(4).cast::<[u8; 4]>().read() },
        [0x43, 0x40, 0xf8, 0xa2]
    );
    unsafe { gate.enable() }.unwrap();
    assert_eq!(
        unsafe { regs.add(4).cast::<[u8; 4]>().read() },
        [0x47, 0x40, 0xf8, 0xa2]
    );
    // The emulated device disappears from the original aperture.
    unsafe { regs.cast::<u32>().write(u32::MAX) };
    assert_eq!(gate.enabled(), Err(Error::Unconfirmed));
    assert_eq!(gate.stop(), Err(Error::Unconfirmed));
    assert_eq!(unsafe { gate.enable() }, Err(Error::Unconfirmed));
    assert_eq!(gate.into_configuration().physical().start().get(), 0x8000);
}

#[test]
fn bus_master_admission_returns_every_rejected_window_unchanged() {
    for (base, length, header, vendor, error) in [
        (0x8000, 256, 0, 1, Error::Window),
        (0x8100, 4096, 0, 1, Error::Window),
        (0x8000, 4096, 1, 1, Error::Function),
        (0x8000, 4096, 0, 0xffff, Error::Function),
    ] {
        let page = Page::endpoint();
        let regs = page.0.get().cast::<u8>();
        unsafe {
            regs.add(14).write(header);
            regs.cast::<u16>().write(u16::to_le(vendor));
        }
        let mut mapping = page.mapping(base, length);
        let (window, actual) = unsafe { EcamBusMaster::admit(mapping.window(), || {}) }
            .err()
            .unwrap();
        assert_eq!(actual, error);
        assert_eq!(
            (
                window.physical().start().get(),
                window.physical().length().get()
            ),
            (base, length)
        );
        assert_eq!(unsafe { regs.add(4).read() }, 0x47);
    }
}
