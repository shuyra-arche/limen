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
            for linear in [false, true] {
                for granule in [false, true] {
                    let idr1 = (u32::from(!linear) << 30) | stream_bits;
                    let idr5 = u32::from(granule) << 4;
                    let description = Description::describe(idr0, idr1, idr5);
                    assert_eq!(description.source(), [idr0, idr1, idr5]);
                    assert_eq!(description.linear_stream_table(), linear);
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
