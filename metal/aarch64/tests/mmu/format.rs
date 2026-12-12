use crate::mmu::description::{Aarch64Mmu, Qualify};
use crate::mmu::format::Descriptors;
use metal::memory::mmu::{
    internal::aarch64::{context::Controls, format::Root},
    treaty::{
        LeafAccess::{ReadExecute, ReadOnly, ReadWrite},
        Memory::{Device, Normal},
        Privilege::{Kernel, User},
    },
};
use metal::model::{InternalAddress, InternalRange, PhysicalAddress};

fn controls() -> Controls {
    Controls {
        mair: 0xff00,
        tcr: 0x0000_0005_b510_3510,
        ttbr0: 0x1000,
        ttbr1: 0x2000,
        sctlr: 1,
    }
}

#[test]
fn rejects_extensions_disabled_walks_and_unsupported_widths() {
    let active = controls();
    for bit in [23, 37, 38, 59] {
        assert!(
            Controls {
                tcr: active.tcr | 1 << bit,
                ..active
            }
            .format(Root::Upper, Aarch64Mmu::describe(5))
            .is_none()
        );
    }
    assert!(
        active
            .format(Root::Upper, Aarch64Mmu::describe(4))
            .is_none()
    );
    assert!(
        active
            .format(Root::Upper, Aarch64Mmu::describe((15 << 28) | 5))
            .is_none()
    );
    assert!(
        Controls { sctlr: 0, ..active }
            .format(Root::Upper, Aarch64Mmu::describe(5))
            .is_none()
    );
}

#[test]
fn distinct_upper_root_and_exact_descriptor_rights() {
    let format = controls()
        .format(Root::Upper, Aarch64Mmu::describe(5))
        .unwrap();
    let zero = PhysicalAddress::new(0);
    assert_eq!(
        format.index(InternalAddress::new(0xffff_0000_0000_0000), 3),
        Some(0)
    );
    assert_eq!(format.index(InternalAddress::new(1 << 48), 3), None);
    assert_eq!(format.branch(PhysicalAddress::new(4096)), Some(0x1003));
    assert_eq!(format.branch(PhysicalAddress::new(1 << 48)), None);
    let user_rx = format.leaf(zero, 0, User, ReadExecute, Normal).unwrap();
    assert_eq!(user_rx, (1 << 53) | 0xfc7);
    let kernel_rw = format.leaf(zero, 1, Kernel, ReadWrite, Normal).unwrap();
    assert_eq!(kernel_rw, (3 << 53) | 0x705);
    assert_eq!(
        format.leaf(zero, 2, User, ReadOnly, Device),
        Some((3 << 53) | 0xec1)
    );
    assert_eq!(format.leaf(zero, 0, Kernel, ReadExecute, Device), None);
    assert_eq!(
        format.leaf(PhysicalAddress::new(4096), 1, User, ReadOnly, Normal),
        None
    );
    assert_eq!(format.leaf(zero, 3, Kernel, ReadOnly, Normal), None);
}

#[test]
fn range_rejects_a_canonical_hole_between_endpoints() {
    let range = |first, end| {
        InternalRange::new(InternalAddress::new(first), InternalAddress::new(end)).unwrap()
    };
    let lower = controls()
        .format(Root::Lower, Aarch64Mmu::describe(5))
        .unwrap();
    let upper = controls()
        .format(Root::Upper, Aarch64Mmu::describe(5))
        .unwrap();
    let high = 0xffff_0000_0000_0000;
    assert!(lower.is_canonical_range(range(0, 1 << 48)));
    assert!(upper.is_canonical_range(range(high, high + 1)));
    assert!(!lower.is_canonical_range(range(0, high + 1)));
    assert!(!upper.is_canonical_range(range(0, high + 1)));
}

#[test]
fn original_memory_model_fields_and_active_width_are_independent() {
    let widths = [32, 36, 40, 42, 44, 48, 52, 56];
    for range in 0..16 {
        for granule in 0..16 {
            let raw = (1 << 40) | (granule << 28) | range;
            let description = Aarch64Mmu::describe(raw);
            assert_eq!(description.source(), raw);
            assert_eq!(
                description.physical_bits(),
                widths.get(range as usize).copied()
            );
            assert_eq!(
                description.supports_4k(),
                match granule {
                    0 | 1 => Some(true),
                    15 => Some(false),
                    _ => None,
                }
            );
            for ips in 0..8 {
                let active = Controls {
                    tcr: (controls().tcr & !(7 << 32)) | (ips << 32),
                    ..controls()
                };
                for root in [Root::Lower, Root::Upper] {
                    assert_eq!(
                        active.format(root, description).is_some(),
                        range <= 7 && ips <= 5 && ips <= range && granule <= 1
                    );
                }
            }
        }
    }
}
