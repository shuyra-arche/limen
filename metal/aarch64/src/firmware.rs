//! Native Arm SMCCC transport on the admitted conduit.

use core::arch::asm;
use metal::firmware::psci::{Conduit, Smccc};

pub struct ArmSmccc;

// Each conduit delivers the original PSCI words to the selected firmware trap.
unsafe impl Smccc for ArmSmccc {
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
