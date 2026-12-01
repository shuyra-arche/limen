//! Validate the virt PCI aperture and configure an EDU memory BAR.
use limen_server::metal::memory::access::treaty::device::DeviceWindow;
fn cell(bytes: &[u8], index: usize) -> u32 {
    u32::from_be_bytes(bytes[index * 4..index * 4 + 4].try_into().unwrap())
}

pub fn prepare(
    cfg: &mut DeviceWindow<'_>,
    ranges: &[u8],
    aperture_slot: Option<u8>,
    order: fn(),
) -> u64 {
    assert_eq!(unsafe { cfg.read_u32(0) }.unwrap(), 0x11e8_1234);
    let saved = unsafe { cfg.read_u32(0x10) }.unwrap();
    assert_eq!(saved & 15, 0);
    assert!(ranges.len().is_multiple_of(28));
    let mut apertures = ranges.chunks_exact(28).filter(|range| {
        cell(range, 0) == 0x0200_0000
            && cell(range, 1) == 0
            && cell(range, 3) == 0
            && cell(range, 2) == cell(range, 4)
            && cell(range, 5) == 0
    });
    let aperture = apertures.next().unwrap();
    assert!(apertures.next().is_none());
    let base = u64::from(cell(aperture, 2));
    let bar = if let Some(slot) = aperture_slot {
        // OpenSBI leaves each endpoint disabled and its 1 MiB BAR
        // unassigned. This fixture exclusively owns the 32-bit aperture.
        assert_eq!(saved, 0);
        assert_eq!(unsafe { cfg.read_u8(4) }.unwrap() & 6, 0);
        base + (u64::from(slot) << 20)
    } else {
        u64::from(saved)
    };
    assert!(
        bar != 0
            && bar.is_multiple_of(1 << 20)
            && bar >= base
            && bar + (1 << 20) <= base + u64::from(cell(aperture, 6))
    );
    if aperture_slot.is_some() {
        unsafe { cfg.write_u32(0x10, bar as u32).unwrap() };
        order();
        assert_eq!(unsafe { cfg.read_u32(0x10) }.unwrap(), bar as u32);
    }
    let cmd = unsafe { cfg.read_u8(4).unwrap() };
    unsafe { cfg.write_u8(4, cmd | 2).unwrap() };
    order();
    assert_ne!(unsafe { cfg.read_u8(4).unwrap() } & 2, 0);
    bar
}
