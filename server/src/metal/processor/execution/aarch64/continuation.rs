//! Native ordinary and asynchronous save shapes and their exact restoration.

use core::{
    arch::naked_asm,
    mem::{MaybeUninit, offset_of},
    ops::Range,
};

use crate::metal::processor::{
    description::aarch64::status::SavedStatus,
    treaty::execution::{NativeFrame, NativeSwitch},
};

use super::{
    cooperative,
    sme::{ENABLED, ZA_SLICES, restore_matrix},
    sve::{PREDICATES, restore_predicates},
};

const MASKED: usize = 0b1111 << 6;

#[repr(C, align(16))]
pub(in crate::metal::processor::execution) struct Saved {
    pub(super) resume: usize,
    pub(super) stack: usize,
    pub(super) preserved: [usize; 11],
    pub(super) fpcr: u64,
    pub(super) fpsr: u64,
    pub(super) vectors: [u128; 8],
}

unsafe impl NativeSwitch for Saved {
    const EMPTY: Self = Self {
        resume: 0,
        stack: 0,
        preserved: [0; 11],
        fpcr: 0,
        fpsr: 0,
        vectors: [0; 8],
    };

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self {
        let mut saved = Self {
            resume: (first as *const ()).addr(),
            stack,
            ..Self::EMPTY
        };
        saved.preserved[0] = (entry as *const ()).addr();
        saved
    }

    #[inline(always)]
    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ()) {
        unsafe { cooperative::switch(outgoing, incoming, argument) };
    }

    #[inline(always)]
    unsafe fn start_stack(
        stack: usize,
        entry: extern "C" fn(*const ()) -> !,
        argument: *const (),
    ) -> ! {
        unsafe { cooperative::start_stack(stack, entry, argument) }
    }
}

impl Saved {
    /// Restore the dispatcher across its ordinary ABI switch, not the
    /// abandoned Unit's register state. X18 is the original platform register.
    fn return_address(
        &self,
        registers: &mut [usize; 31],
        simd: &mut [u128; 32],
        stack: &mut usize,
        fpcr: &mut u64,
        fpsr: &mut u64,
    ) -> usize {
        let platform = registers[18];
        *registers = [0; 31];
        registers[18] = platform;
        registers[19..30].copy_from_slice(&self.preserved);
        registers[30] = self.resume;
        *simd = [0; 32];
        simd[8..16].copy_from_slice(&self.vectors);
        *stack = self.stack;
        *fpcr = self.fpcr;
        *fpsr = self.fpsr;
        self.resume
    }
}

#[unsafe(naked)]
unsafe extern "C" fn first() -> ! {
    naked_asm!("blr x19", "brk #0")
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub(in crate::metal::processor::execution) struct Frame {
    pub(super) registers: [usize; 31],
    pub(super) stack: usize,
    pub(super) pc: usize,
    pub(super) state: usize,
    pub(super) fpcr: u64,
    pub(super) fpsr: u64,
    pub(super) simd: [u128; 32],
    pub(super) predicates: [u16; PREDICATES],
    pub(super) scalable: u16,
    pub(super) streaming: usize,
    // The native marker controls access. An inactive ZA needs no image.
    pub(super) matrix: MaybeUninit<[u128; ZA_SLICES + 4]>,
}

const _: () = {
    assert!(size_of::<Saved>() == 256);
    assert!(size_of::<Frame>() == 1168);
};

unsafe impl NativeFrame for Frame {
    type Saved = Saved;

    fn valid_for(&self, span: &Range<usize>) -> bool {
        SavedStatus::from_bits(self.state).el1h()
            && self.stack.is_multiple_of(16)
            && self.pc.is_multiple_of(4)
            && span.contains(&self.pc)
    }

    unsafe fn return_to(&mut self, saved: &Self::Saved) {
        self.pc = saved.return_address(
            &mut self.registers,
            &mut self.simd,
            &mut self.stack,
            &mut self.fpcr,
            &mut self.fpsr,
        );
        self.state |= MASKED;
        self.predicates.fill(0);
        self.streaming &= ENABLED;
    }

    unsafe fn resume(&self, outgoing: *mut Self::Saved) {
        let incoming = Saved::initial(self.stack, enter_frame);
        unsafe { Saved::switch(outgoing, &incoming, core::ptr::from_ref(self).cast()) };
    }
}

/// Restore either the original IRQ frame or a retained asynchronous frame.
/// Both paths enter with the permanent SP_EL0 relation restored and EL1h
/// stack selection. Do not touch the frame's memory after restoring X0.
#[unsafe(naked)]
pub(super) extern "C" fn enter_frame(_frame: *const ()) -> ! {
    naked_asm!(
        ".arch_extension sme",
        "ldr x2, [x0, #{streaming}]",
        "tbz x2, #2, 4f",
        // Changing streaming mode can clear the overlapping vector
        // register file. Establish SVCR before restoring any registers.
        "and x1, x2, #3",
        "msr S3_3_C4_C2_2, x1",
        "isb",
        "tbz x2, #1, 4f",
        "add x1, x0, #{matrix}",
        "bl {restore_matrix}",
        "4:",
        "ldp x1, x2, [x0, #{pc}]",
        "msr ELR_EL1, x1",
        "msr SPSR_EL1, x2",
        "ldp x1, x2, [x0, #{fpcr}]",
        "msr FPCR, x1",
        "msr FPSR, x2",
        "ldp q0, q1, [x0, #{simd} + 0]",
        "ldp q2, q3, [x0, #{simd} + 32]",
        "ldp q4, q5, [x0, #{simd} + 64]",
        "ldp q6, q7, [x0, #{simd} + 96]",
        "ldp q8, q9, [x0, #{simd} + 128]",
        "ldp q10, q11, [x0, #{simd} + 160]",
        "ldp q12, q13, [x0, #{simd} + 192]",
        "ldp q14, q15, [x0, #{simd} + 224]",
        "ldp q16, q17, [x0, #{simd} + 256]",
        "ldp q18, q19, [x0, #{simd} + 288]",
        "ldp q20, q21, [x0, #{simd} + 320]",
        "ldp q22, q23, [x0, #{simd} + 352]",
        "ldp q24, q25, [x0, #{simd} + 384]",
        "ldp q26, q27, [x0, #{simd} + 416]",
        "ldp q28, q29, [x0, #{simd} + 448]",
        "ldp q30, q31, [x0, #{simd} + 480]",
        "ldrh w1, [x0, #{scalable}]",
        "cbz w1, 2f",
        "add x1, x0, #{predicates}",
        "bl {restore_predicates}",
        "2:",
        "ldr x1, [x0, #{stack}]",
        "mov sp, x1",
        "ldp x2, x3, [x0, #16]",
        "ldp x4, x5, [x0, #32]",
        "ldp x6, x7, [x0, #48]",
        "ldp x8, x9, [x0, #64]",
        "ldp x10, x11, [x0, #80]",
        "ldp x12, x13, [x0, #96]",
        "ldp x14, x15, [x0, #112]",
        "ldp x16, x17, [x0, #128]",
        "ldp x18, x19, [x0, #144]",
        "ldp x20, x21, [x0, #160]",
        "ldp x22, x23, [x0, #176]",
        "ldp x24, x25, [x0, #192]",
        "ldp x26, x27, [x0, #208]",
        "ldp x28, x29, [x0, #224]",
        "ldr x30, [x0, #240]",
        "ldr x1, [x0, #8]",
        "ldr x0, [x0]",
        "eret",
        pc = const offset_of!(Frame, pc),
        stack = const offset_of!(Frame, stack),
        fpcr = const offset_of!(Frame, fpcr),
        simd = const offset_of!(Frame, simd),
        predicates = const offset_of!(Frame, predicates),
        scalable = const offset_of!(Frame, scalable),
        restore_predicates = sym restore_predicates,
        restore_matrix = sym restore_matrix,
        streaming = const offset_of!(Frame, streaming),
        matrix = const offset_of!(Frame, matrix),
    );
}
