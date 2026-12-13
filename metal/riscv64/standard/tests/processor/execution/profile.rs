use super::*;

#[test]
fn integer_save_shape_requires_masked_interrupts_and_all_extensions_off() {
    for fs in 0..4 {
        for vs in 0..4 {
            for xs in 0..4 {
                for enabled in [false, true] {
                    for supervisor in [false, true] {
                        let bits = (fs << 13)
                            | (vs << 9)
                            | (xs << 15)
                            | (usize::from(enabled) << 1)
                            | (usize::from(supervisor) << 8);
                        assert_eq!(
                            integer(Status::from_bits(bits)),
                            !enabled && fs == 0 && vs == 0 && xs == 0
                        );
                    }
                }
            }
        }
    }
}
