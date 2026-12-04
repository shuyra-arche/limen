//! Actual non-streaming SVE predicate and FFR capture.

use core::{
    arch::{asm, naked_asm},
    ptr,
};
use guest::platform::Vector;
use limen_server::metal::{
    interrupt::{aarch64::internal::timer::LocalTimer, treaty::TimerReceipt},
    processor::treaty::InstallError,
};

static ZA: [u8; 16] = [0x47; 16];
static ZT0: [u8; 64] = [0x8a; 64];

fn install(streaming: bool) -> bool {
    let cpacr: usize;
    unsafe {
        asm!("mrs {}, CPACR_EL1", out(reg) cpacr, options(nostack));
        asm!(
            "msr CPACR_EL1, {cpacr}",
            "msr S3_0_C1_C2_0, {length}",
            "isb",
            cpacr = in(reg) cpacr | (3 << 16) | if streaming { 3 << 24 } else { 0 },
            length = in(reg) 1usize,
            options(nostack),
        );
    }
    let tile = if streaming {
        let features: u64;
        unsafe {
            asm!("mrs {}, S3_0_C0_C4_5", out(reg) features, options(nostack));
        }
        assert_ne!(features & (1 << 63), 0);
        let tile = (features >> 56) & 0xf != 0;
        unsafe {
            asm!(
                "msr S3_0_C1_C2_6, {}",
                "isb",
                in(reg) (1u64 << 31) | if tile { 1 << 30 } else { 0 },
                options(nostack),
            );
        }
        tile
    } else {
        false
    };
    assert_eq!(super::timer::try_install(), Err(InstallError::Context));
    unsafe {
        asm!("msr S3_0_C1_C2_0, xzr", "isb", options(nostack));
    }
    super::timer::install();
    tile
}

fn after(_: &mut LocalTimer<'_, '_, 'static>, _: TimerReceipt<'_>) {
    let mut prior = [u16::MAX; 2];
    unsafe { overwrite(prior.as_mut_ptr()) };
    assert_eq!(prior, [0; 2]);
}

fn after_streaming(timer: &mut LocalTimer<'_, '_, 'static>, receipt: TimerReceipt<'_>) {
    let state: usize;
    unsafe {
        asm!("mrs {}, S3_3_C4_C2_2", out(reg) state, options(nostack));
    }
    assert_eq!(state, 0);
    after(timer, receipt);
    unsafe {
        asm!(
            ".arch_extension sme",
            "smstart",
            "zero {{za}}",
            "smstop",
            "isb",
            options(nostack)
        );
    }
}

pub(super) fn check(timer: &mut LocalTimer<'_, '_, 'static>, until: u64, profile: Vector) {
    let streaming = profile == Vector::Sme128;
    let tile = install(streaming);
    let after: fn(&mut LocalTimer<'_, '_, 'static>, TimerReceipt<'_>) =
        if streaming { after_streaming } else { after };
    super::timer::capture(timer, Some(after), |returned| {
        assert!(unsafe {
            interruptible(
                returned.as_ptr(),
                until,
                streaming,
                ZA.as_ptr(),
                if tile { ZT0.as_ptr() } else { ptr::null() },
            )
        });
    });
    limen_server::metal::platform::boot::treaty::write(match (streaming, tile) {
        (true, true) => "PASS arm-sme vl=128 streaming=1 za=1 zt0=1 isolated=1\n",
        (true, false) => "PASS arm-sme vl=128 streaming=1 za=1 isolated=1\n",
        _ => "PASS arm-sve vl=128 wider-rejected=1 overlap=1 predicates=1 ffr=1 isolated=1\n",
    });
}

#[unsafe(naked)]
unsafe extern "C" fn interruptible(
    _returned: *const bool,
    _until: u64,
    _streaming: bool,
    _matrix: *const u8,
    _tile: *const u8,
) -> bool {
    naked_asm!(
        ".arch_extension sve",
        ".arch_extension sme2",
        "sub sp, sp, #64",
        "cbz w2, 1f",
        "smstart",
        "isb",
        "mov w12, #15",
        "ldr za[w12, 0], [x3]",
        "cbz x4, 1f",
        "ldr zt0, [x4]",
        "1:",
        "ptrue p5.b, vl2",
        "ptrue p15.b, vl4",
        "ptrue p0.b, vl8",
        "wrffr p0.b",
        "dup z16.b, #0x44",
        "msr daifclr, #2",
        "isb",
        "2: ldarb w5, [x0]",
        "cbnz w5, 3f",
        "mrs x5, CNTVCT_EL0",
        "cmp x5, x1",
        "b.lo 2b",
        "b 4f",
        "3: msr daifset, #2",
        "isb",
        "str p5, [sp]",
        "ldrh w5, [sp]",
        "cmp w5, #3",
        "b.ne 4f",
        "str p15, [sp]",
        "ldrh w5, [sp]",
        "cmp w5, #15",
        "b.ne 4f",
        "rdffr p0.b",
        "str p0, [sp]",
        "ldrh w5, [sp]",
        "cmp w5, #255",
        "b.ne 4f",
        "umov w5, v16.b[15]",
        "cmp w5, #0x44",
        "b.ne 4f",
        "cbz w2, 5f",
        "mrs x5, S3_3_C4_C2_2",
        "cmp x5, #3",
        "b.ne 4f",
        "mov w12, #15",
        "str za[w12, 0], [sp]",
        "ldp x5, x6, [sp]",
        "ldp x7, x8, [x3]",
        "cmp x5, x7",
        "ccmp x6, x8, #0, eq",
        "b.ne 4f",
        "cbz x4, 5f",
        "str zt0, [sp]",
        "mov x5, #0",
        "7: ldr x6, [sp, x5]",
        "ldr x7, [x4, x5]",
        "cmp x6, x7",
        "b.ne 4f",
        "add x5, x5, #8",
        "cmp x5, #64",
        "b.lo 7b",
        "5: mov w0, #1",
        "b 6f",
        "4: msr daifset, #2",
        "isb",
        "mov w0, wzr",
        "6: cbz w2, 8f",
        "smstop",
        "isb",
        "8: add sp, sp, #64",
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
