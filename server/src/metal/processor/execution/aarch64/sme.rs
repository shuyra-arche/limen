//! Exact ZA and ZT0 save images for streaming VL=128.

use core::arch::naked_asm;

pub(super) const ENABLED: usize = 1 << 2;
pub(super) const HAS_ZT0: usize = 1 << 3;
pub(super) const ZA_SLICES: usize = 16;

#[unsafe(naked)]
pub(super) unsafe extern "C" fn save_matrix(_material: *mut u128, _state: usize) {
    naked_asm!(
        ".arch_extension sme2",
        "mov w12, wzr",
        "2: str za[w12, 0], [x0]",
        "add x0, x0, #16",
        "add w12, w12, #1",
        "cmp w12, #{slices}",
        "b.lo 2b",
        "tst x1, #{zt0}",
        "b.eq 3f",
        "str zt0, [x0]",
        "3: ret",
        slices = const ZA_SLICES,
        zt0 = const HAS_ZT0,
    );
}

// Keep X0 (the original Frame pointer) through this native return prefix.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn restore_matrix(
    _frame: *const (),
    _material: *const u128,
    _state: usize,
) {
    naked_asm!(
        ".arch_extension sme2",
        "mov w12, wzr",
        "2: ldr za[w12, 0], [x1]",
        "add x1, x1, #16",
        "add w12, w12, #1",
        "cmp w12, #{slices}",
        "b.lo 2b",
        "tst x2, #{zt0}",
        "b.eq 3f",
        "ldr zt0, [x1]",
        "3: ret",
        slices = const ZA_SLICES,
        zt0 = const HAS_ZT0,
    );
}
