use super::{MapError, MemoryUse};
use crate::firmware::uefi::Loader;
use crate::model::{ByteLength, PhysicalAddress, PhysicalRange};

fn range(start: u64, length: u64) -> PhysicalRange {
    PhysicalAddress::new(start)
        .range(ByteLength::new(length))
        .unwrap()
}

#[test]
fn loader_keeps_original_stride_classification_and_single_descriptor_coverage() {
    #[repr(align(8))]
    struct Storage([u8; 6 * 48]);
    let mut storage = Storage([0; 6 * 48]);
    let descriptors = [
        (7u32, 0x6000u64, 1u64 << 63),
        (2, 0x1000, 0),
        (2, 0x2000, 0),
        (9, 0x3000, 0),
        (10, 0x4000, 0),
        (7, 0x5000, 0),
    ];
    for (entry, (kind, base, attributes)) in storage.0.chunks_exact_mut(48).zip(descriptors) {
        entry[..4].copy_from_slice(&kind.to_le_bytes());
        entry[8..16].copy_from_slice(&base.to_le_bytes());
        entry[24..32].copy_from_slice(&1u64.to_le_bytes());
        entry[32..40].copy_from_slice(&attributes.to_le_bytes());
        entry[40..].fill(0xff);
    }
    let mut loader = Loader {
        image: range(0x8000, 4096),
        descriptors: &storage.0,
        stride: 48,
        version: 1,
        descriptor_limit: 5,
        device_tree: None,
        acpi: None,
    };
    assert_eq!(loader.memory_map().err(), Some(MapError::Capacity));
    loader.descriptor_limit = 6;
    let map = loader.memory_map().unwrap();
    assert!(core::ptr::eq(map.descriptors(), &storage.0[..]));
    assert_eq!(map.regions().len(), 6);
    assert_eq!(
        map.regions().next().unwrap().memory_use(),
        MemoryUse::Reserved
    );
    assert_eq!(
        map.regions().nth(1).unwrap().memory_use(),
        MemoryUse::Reclaimable
    );
    assert!(
        map.conventional()
            .map(|r| r.physical)
            .eq([range(0x5000, 4096)])
    );
    assert!(map.covers_loader_data(range(0x1000, 4096)));
    assert!(!map.covers_loader_data(range(0x1fff, 2)));
    assert!(!map.covers_loader_data(range(0x3000, 1)));
    assert!(map.covers_acpi(range(0x3000, 4096)));
    assert!(map.covers_acpi(range(0x4000, 4096)));
    assert!(!map.covers_acpi(range(0x3fff, 2)));
    assert!(!map.covers_acpi(range(0x2000, 1)));
}
