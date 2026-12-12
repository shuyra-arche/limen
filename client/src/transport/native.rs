//! Register handoff in a Limen User(0x8004) execution context.

use super::{Frame, Transport};
use core::{arch::asm, marker::PhantomData};

/// Local to the execution context whose ABI the caller established.
pub struct Native(PhantomData<*mut ()>);

impl Native {
    /// # Safety
    /// Every use must run in a Limen User(0x8004) context that implements
    /// the documented register, memory and continuation contract.
    pub unsafe fn new() -> Self {
        Self(PhantomData)
    }
}

impl Transport for Native {
    fn invoke(&mut self, mut frame: Frame<'_>) -> [u64; 3] {
        let selector = frame.selector().word();
        let [a, b, c, d, e, f] = frame.words();
        let (tag, first, second);

        // SAFETY: Native requires the matching User ABI. Frame owns the
        // exclusive output borrow until return. The trap may access memory.
        unsafe {
            #[cfg(target_arch = "riscv64")]
            asm!("ecall",
                in("a7") selector,
                inlateout("a0") a => tag, inlateout("a1") b => first, inlateout("a2") c => second,
                in("a3") d, in("a4") e, in("a5") f,
            );
            #[cfg(target_arch = "aarch64")]
            asm!("svc #0",
                in("x8") selector,
                inlateout("x0") a => tag, inlateout("x1") b => first, inlateout("x2") c => second,
                in("x3") d, in("x4") e, in("x5") f,
            );
            #[cfg(target_arch = "x86_64")]
            asm!("syscall",
                inlateout("rax") selector => tag,
                in("rdi") a, in("rsi") b, inlateout("rdx") c => first,
                in("r10") d, inlateout("r8") e => second, in("r9") f,
                lateout("rcx") _, lateout("r11") _,
            );
        }
        [tag, first, second]
    }
}
