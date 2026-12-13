//! AArch64 GIC system register transport.

use crate::interrupt::gic::cpu_interface::operations::{EoiMode, Group1Registers};
use core::arch::asm;

pub struct SystemRegisters;

unsafe impl Group1Registers for SystemRegisters {
    unsafe fn status() -> (usize, usize) {
        let el: usize;
        let mask: usize;
        unsafe {
            asm!("mrs {}, CurrentEL", "mrs {}, DAIF", out(reg) el, out(reg) mask,
                 options(nostack, nomem));
        }
        (el, mask)
    }

    unsafe fn features() -> u64 {
        let features: u64;
        unsafe { asm!("mrs {}, ID_AA64PFR0_EL1", out(reg) features, options(nostack, nomem)) };
        features
    }

    unsafe fn mode() -> Option<EoiMode> {
        let sre: u64;
        unsafe { asm!("mrs {}, ICC_SRE_EL1", out(reg) sre, options(nostack, nomem)) };
        if sre & 1 == 0 {
            return None;
        }
        let control: u64;
        let group: u64;
        unsafe {
            asm!("mrs {}, ICC_CTLR_EL1", "mrs {}, ICC_IGRPEN1_EL1", out(reg) control,
                 out(reg) group, options(nostack, nomem));
        }
        (group & 1 != 0).then_some(if control & (1 << 1) == 0 {
            EoiMode::Combined
        } else {
            EoiMode::Split
        })
    }

    unsafe fn priorities() -> (u8, u8) {
        let mask: u64;
        let running: u64;
        unsafe {
            asm!("mrs {}, ICC_PMR_EL1", "mrs {}, ICC_RPR_EL1", out(reg) mask,
                 out(reg) running, options(nostack, nomem, preserves_flags));
        }
        (mask as u8, running as u8)
    }

    unsafe fn signal(address: u64) {
        unsafe {
            asm!("dsb ishst", "msr ICC_SGI1R_EL1, {}", "isb", in(reg) address, options(nostack))
        };
    }

    unsafe fn acknowledge() -> u64 {
        let claim: u64;
        unsafe { asm!("mrs {}, ICC_IAR1_EL1", "dsb sy", out(reg) claim, options(nostack)) };
        claim
    }

    unsafe fn end(id: u32) {
        unsafe {
            asm!("dsb sy", "msr ICC_EOIR1_EL1, {}", "isb", in(reg) u64::from(id), options(nostack));
        }
    }

    unsafe fn deactivate(id: u32) {
        unsafe {
            asm!("dsb sy", "msr ICC_DIR_EL1, {}", "isb", in(reg) u64::from(id), options(nostack));
        }
    }
}
