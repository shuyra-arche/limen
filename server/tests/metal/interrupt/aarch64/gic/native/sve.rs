//! Actual non-streaming SVE predicate and FFR capture.

use core::{
    arch::{asm, naked_asm},
    sync::atomic::AtomicBool,
};
use limen_server::metal::{interrupt::treaty::TimerReceipt, processor::treaty::InstallError};

pub(super) fn install() {
    let cpacr: usize;
    unsafe {
        asm!("mrs {}, CPACR_EL1", out(reg) cpacr, options(nostack));
        asm!(
            "msr CPACR_EL1, {cpacr}",
            "msr S3_0_C1_C2_0, {length}",
            "isb",
            cpacr = in(reg) cpacr | (3 << 16),
            length = in(reg) 1usize,
            options(nostack),
        );
    }
    assert_eq!(super::timer::try_install(), Err(InstallError::Context));
    unsafe {
        asm!("msr S3_0_C1_C2_0, xzr", "isb", options(nostack));
    }
    super::timer::install();
}

pub(super) fn after(_: TimerReceipt<'_>) {
    let mut prior = [u16::MAX; 2];
    unsafe { overwrite(prior.as_mut_ptr()) };
    assert_eq!(prior, [0; 2]);
}

pub(super) fn wait(returned: &AtomicBool, until: u64) {
    assert!(unsafe { interruptible(returned.as_ptr(), until) });
    limen_server::metal::platform::boot::treaty::write(
        "PASS arm-sve vl=128 wider-rejected=1 overlap=1 predicates=1 ffr=1 isolated=1\n",
    );
}

#[unsafe(naked)]
unsafe extern "C" fn interruptible(_returned: *const bool, _until: u64) -> bool {
    naked_asm!(
        ".arch_extension sve",
        "sub sp, sp, #16",
        "ptrue p5.b, vl2",
        "ptrue p15.b, vl4",
        "ptrue p0.b, vl8",
        "wrffr p0.b",
        "dup z16.b, #0x44",
        "msr daifclr, #2",
        "isb",
        "2: ldarb w2, [x0]",
        "cbnz w2, 3f",
        "mrs x2, CNTVCT_EL0",
        "cmp x2, x1",
        "b.lo 2b",
        "b 4f",
        "3: msr daifset, #2",
        "isb",
        "str p5, [sp]",
        "ldrh w2, [sp]",
        "cmp w2, #3",
        "b.ne 4f",
        "str p15, [sp]",
        "ldrh w2, [sp]",
        "cmp w2, #15",
        "b.ne 4f",
        "rdffr p0.b",
        "str p0, [sp]",
        "ldrh w2, [sp]",
        "cmp w2, #255",
        "b.ne 4f",
        "umov w2, v16.b[15]",
        "cmp w2, #0x44",
        "cset w0, eq",
        "b 5f",
        "4: msr daifset, #2",
        "isb",
        "mov w0, wzr",
        "5: add sp, sp, #16",
        "ret",
    );
}

#[unsafe(naked)]
unsafe extern "C" fn overwrite(_prior: *mut u16) {
    naked_asm!(
        ".arch_extension sve",
        "str p5, [x0]",
        "rdffr p0.b",
        "str p0, [x0, #1, mul vl]",
        "ptrue p5.b",
        "pfalse p15.b",
        "wrffr p5.b",
        "dup z16.b, #0x55",
        "ret",
    );
}
