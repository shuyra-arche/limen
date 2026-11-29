//! Predicate and FFR state for the admitted SVE VL=128 shape.

use core::arch::naked_asm;

pub(super) const PREDICATES: usize = 17;

// With VL=128, the complete Z registers alias the Q registers exactly.
// These prefixes run only after the native caller qualifies actual VL.
#[unsafe(naked)]
pub(super) unsafe extern "C" fn save_predicates(_material: *mut u16) {
    naked_asm!(
        ".arch_extension sve",
        ".irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
        "str p\\n, [x0, #\\n, mul vl]",
        ".endr",
        "rdffr p0.b",
        "str p0, [x0, #16, mul vl]",
        "b {clear}",
        clear = sym clear_predicates,
    );
}

#[unsafe(naked)]
pub(super) unsafe extern "C" fn restore_predicates(_frame: *const (), _material: *const u16) {
    naked_asm!(
        ".arch_extension sve",
        "ldr p0, [x1, #16, mul vl]",
        "wrffr p0.b",
        ".irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15",
        "ldr p\\n, [x1, #\\n, mul vl]",
        ".endr",
        "ret",
    );
}

#[unsafe(naked)]
pub(super) unsafe extern "C" fn clear_predicates() {
    naked_asm!(
        ".arch_extension sve",
        ".irp predicate, p0.b,p1.b,p2.b,p3.b,p4.b,p5.b,p6.b,p7.b,p8.b,p9.b,p10.b,p11.b,p12.b,p13.b,p14.b,p15.b",
        "pfalse \\predicate",
        ".endr",
        "wrffr p0.b",
        "ret",
    );
}
