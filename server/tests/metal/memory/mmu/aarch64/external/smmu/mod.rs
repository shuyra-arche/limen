use super::{Error, Profile, translation::Format};
use limen_treaty::model::PhysicalAddress;

#[test]
fn stage_two_requires_the_aarch64_format_and_4k_granule() {
    let profile = Profile {
        stage_two: true,
        granule_4k: true,
        enabled: false,
        aarch64_tables: true,
    };
    let format = Format::new(profile).expect("supported profile");
    assert_eq!(
        format.stream(PhysicalAddress::new(0x2000), 2).unwrap()[3],
        0x2000
    );
    assert_eq!(
        format.branch(PhysicalAddress::new(1 << 32)),
        Err(Error::Window)
    );
    for profile in [
        Profile {
            stage_two: false,
            ..profile
        },
        Profile {
            granule_4k: false,
            ..profile
        },
        Profile {
            aarch64_tables: false,
            ..profile
        },
    ] {
        assert!(matches!(Format::new(profile), Err(Error::Rejected)));
    }
}

#[test]
fn description_preserves_id_registers_independent_of_enabled_state() {
    use super::Description;

    for idr0 in 0..16 {
        for stream_bits in 0..64 {
            for preset in [false, true] {
                for granule in [false, true] {
                    let idr1 = (u32::from(preset) << 30) | stream_bits;
                    let idr5 = u32::from(granule) << 4;
                    let description = Description::describe(idr0, idr1, idr5);
                    assert_eq!(description.source(), [idr0, idr1, idr5]);
                    assert_eq!(description.tables_preset(), preset);
                    assert_eq!(description.stream_bits(), stream_bits);
                    for enabled in [false, true] {
                        let profile = description.profile(enabled);
                        assert_eq!(profile.enabled, enabled);
                        assert_eq!(profile.stage_two, idr0 & 1 != 0);
                        assert_eq!(profile.aarch64_tables, idr0 & 8 != 0);
                        assert_eq!(profile.granule_4k, granule);
                        assert_eq!(Format::new(profile).is_ok(), idr0 & 9 == 9 && granule);
                    }
                }
            }
        }
    }
}

#[test]
fn owned_stage_two_tables_reject_iova_aliases_and_encode_exact_device_rights() {
    use crate::metal::memory::mmu::external::table::{Format as ExternalFormat, LeafAccess};
    use limen_treaty::model::ExternalAddress;

    let format = Format::new(Profile {
        stage_two: true,
        granule_4k: true,
        enabled: true,
        aarch64_tables: true,
    })
    .unwrap();
    assert_eq!(format.levels(), 3);
    assert_eq!(format.entries(2), 4);
    assert_eq!(format.entries(1), 512);
    use crate::metal::memory::mmu::treaty::TableFormat;
    #[repr(align(4096))]
    struct Page([core::mem::MaybeUninit<u8>; 4096]);
    let mut root = Page([core::mem::MaybeUninit::new(0); 4096]);
    assert!(format.private_entry(2, &mut root.0, 3).is_some());
    assert!(format.private_entry(2, &mut root.0, 4).is_none());
    assert!(format.accepts_iova(ExternalAddress::new(u64::from(u32::MAX))));
    assert!(!format.accepts_iova(ExternalAddress::new(1 << 32)));
    let frame = PhysicalAddress::new(0xffff_f000);
    assert!(format.table_page(frame));
    assert!(!format.table_page(PhysicalAddress::new(1 << 32)));
    assert_eq!(format.branch_word(0, frame), None);
    assert_eq!(format.branch_word(2, frame), Some(frame.get() | 3));
    for (access, s2ap) in [
        (LeafAccess::Read, 1),
        (LeafAccess::Write, 2),
        (LeafAccess::ReadWrite, 3),
    ] {
        let leaf = format.leaf_word(frame, access).unwrap();
        assert_eq!((leaf >> 6) & 3, s2ap);
        assert_ne!(leaf & (1 << 54), 0);
        assert_eq!(format.leaf_word(PhysicalAddress::new(4097), access), None);
    }
}
