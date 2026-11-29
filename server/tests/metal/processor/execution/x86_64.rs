use super::{Cr0, Cr4, StateControl, X86Isa, XsaveReport, avx_xstate, base_xcr0};
use crate::metal::processor::description::x86_64::isa::Cpuid;

fn control(edx: u32, ecx: u32, cr0: usize, cr4: usize) -> Option<StateControl> {
    StateControl::select(
        X86Isa::describe(Cpuid::LeafOne([ecx, edx])),
        Cr0::from_bits(cr0),
        Cr4::from_bits(cr4),
        XsaveReport::from_ecx(ecx),
    )
}

#[test]
fn x86_cooperative_profile_checks_each_enabled_component() {
    let edx = (7 << 24) | 1;
    let fxsr = 1 << 9;
    let extended = fxsr | (1 << 18);
    assert_eq!(control(edx, 0, 0, fxsr), Some(StateControl::Legacy));
    for bit in [0, 24, 25, 26] {
        assert_eq!(control(edx ^ (1 << bit), 0, 0, fxsr), None);
    }
    for cr0 in [1 << 2, 1 << 3] {
        assert_eq!(control(edx, 0, cr0, fxsr), None);
    }
    assert_eq!(control(edx, 0, 0, 0), None);
    assert_eq!(control(edx, 0, 0, fxsr | (1 << 23)), None);
    for bits in 0..4 {
        let expected = (bits == 3).then_some(StateControl::Xcr0);
        assert_eq!(control(edx, bits << 26, 0, extended), expected);
    }
    assert_eq!(control(edx, 3 << 26, 0, fxsr), None);
    assert!(base_xcr0(3));
    for bits in [0, 1, 2, 7, (1 << 32) | 3] {
        assert!(!base_xcr0(bits));
    }
    let ymm = [256, 576, 0, 0];
    assert!(avx_xstate(7, true, 832, ymm));
    for mask in [3, 0x27, (1 << 32) | 7] {
        assert!(!avx_xstate(mask, true, 832, ymm));
    }
    assert!(!avx_xstate(7, false, 832, ymm));
    assert!(!avx_xstate(7, true, 960, ymm));
    assert!(!avx_xstate(7, true, 832, [256, 640, 0, 0]));
    assert!(!avx_xstate(7, true, 832, [256, 576, 1, 0]));
}
