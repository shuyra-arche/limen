//! Native Arm SMCCC transport on the admitted conduit.

use core::arch::asm;
use metal::firmware::psci::{Conduit, PsciError, PsciVersion, Smccc};

use crate::psci::{self, AFFINITY_INFO, CPU_OFF, CPU_ON, FEATURES, SYSTEM_OFF};
pub struct ArmSmccc;

// Each conduit delivers the original PSCI words to the selected firmware trap.
unsafe impl Smccc for ArmSmccc {
    unsafe fn verify(conduit: Conduit, minimum: PsciVersion) -> Result<PsciVersion, PsciError> {
        psci::verify(minimum, |function, argument| unsafe {
            invoke(conduit, function, argument, 0, 0)
        })
    }
    unsafe fn cpu_on(
        conduit: Conduit,
        processor: usize,
        entry: *const (),
        context: usize,
    ) -> Result<(), isize> {
        match unsafe { invoke(conduit, CPU_ON, processor, entry.addr(), context) as i32 } {
            0 => Ok(()),
            code => Err(code as isize),
        }
    }
    unsafe fn cpu_off(conduit: Conduit, version: PsciVersion) -> PsciError {
        if version.major >= 1 {
            let features = unsafe { invoke(conduit, FEATURES, CPU_OFF, 0, 0) } as i32;
            if features < 0 {
                return PsciError::Firmware(features);
            }
        }
        let result = unsafe { invoke(conduit, CPU_OFF, 0, 0, 0) } as i32;
        PsciError::Firmware(result)
    }
    unsafe fn affinity(conduit: Conduit, affinity: usize, online: bool) -> Result<(), PsciError> {
        let raw = unsafe { invoke(conduit, AFFINITY_INFO, affinity, 0, 0) } as i32;
        match raw {
            0 if online => Ok(()),
            1 if !online => Ok(()),
            code if code < 0 => Err(PsciError::Firmware(code)),
            _ => Err(PsciError::Affinity),
        }
    }
    unsafe fn system_off(conduit: Conduit) {
        let _ = unsafe { invoke(conduit, SYSTEM_OFF, 0, 0, 0) };
    }
}
unsafe fn invoke(
    conduit: Conduit,
    function: usize,
    first: usize,
    second: usize,
    third: usize,
) -> isize {
    match conduit {
        Conduit::Hvc => unsafe { hvc(function, first, second, third) },
        Conduit::Smc => unsafe { smc(function, first, second, third) },
    }
}

macro_rules! conduit {
    ($call:ident, $instruction:literal) => {
        /// # Safety
        /// The caller has admitted this conduit for the executing processor
        /// and satisfies the function's input, memory and lifetime constraints.
        #[inline]
        pub unsafe fn $call(function: usize, first: usize, second: usize, third: usize) -> isize {
            let result;
            unsafe {
                asm!("dsb sy", $instruction, inout("x0") function => result,
                    in("x1") first, in("x2") second, in("x3") third,
                    clobber_abi("C"), options(nostack));
            }
            result
        }
    };
}

conduit!(hvc, "hvc #0");
conduit!(smc, "smc #0");
