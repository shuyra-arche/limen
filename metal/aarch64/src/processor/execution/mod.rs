//! Native AAPCS64 continuation and permanent EL1 IRQ entry.

use core::arch::asm;
use metal::processor::{
    description::aarch64::status::SavedStatus, execution::arm::STREAMING_ENABLED,
};
use metal::processor::{
    entry::arm::Vectors,
    execution::arm::{Entry, Execution, ExecutionSet, Frame, Saved, UserFrame},
};

mod cooperative;
mod irq;
mod restore;
mod sme;
mod sve;
mod user;

unsafe extern "Rust" {
    static LIMEN_ARM_EXECUTION: ExecutionSet;
}

const _: () = {
    assert!(size_of::<Saved>() == 256);
    assert!(size_of::<Frame>() == 1168);
    assert!(size_of::<UserFrame>() == 288);
    assert!(core::mem::offset_of!(UserFrame, stack) == 248);
};

pub struct El1Execution;

// The IRQ stack and dispatch are installed explicitly by the Image consumer.
unsafe impl Execution for El1Execution {
    unsafe fn profile_ready() -> bool {
        crate::execution_profile::ready()
    }
    fn valid_frame(frame: &Frame, span: &core::ops::Range<usize>) -> bool {
        SavedStatus::from_bits(frame.state).el1h()
            && frame.stack.is_multiple_of(16)
            && frame.pc.is_multiple_of(4)
            && span.contains(&frame.pc)
    }
    /// Project an ordinary dispatcher after its exact return was admitted.
    ///
    /// # Safety
    /// The caller owns this frame and the original saved dispatcher. The
    /// replaced asynchronous state is already retained or legally abandoned.
    unsafe fn project_dispatcher(frame: &mut Frame, saved: &Saved) {
        const MASKED: usize = 0b1111 << 6;
        let platform = frame.registers[18];
        frame.registers = [0; 31];
        frame.registers[18] = platform;
        frame.registers[19..30].copy_from_slice(&saved.preserved);
        frame.registers[30] = saved.resume;
        frame.simd = [0; 32];
        frame.simd[8..16].copy_from_slice(&saved.vectors);
        frame.stack = saved.stack;
        frame.fpcr = saved.fpcr;
        frame.fpsr = saved.fpsr;
        frame.pc = saved.resume;
        frame.state |= MASKED;
        frame.predicates.fill(0);
        frame.streaming &= STREAMING_ENABLED;
    }

    const VECTORS: Vectors = irq::vectors;
    const SWITCH: unsafe extern "C" fn(*mut Saved, *const Saved, *const ()) = cooperative::switch;
    const START_STACK: unsafe extern "C" fn(usize, Entry, *const ()) -> ! =
        cooperative::start_stack;
    const ENTER_USER: unsafe extern "C" fn(*mut UserFrame) = user::enter;

    fn initial(stack: usize, entry: Entry) -> Saved {
        cooperative::initial(stack, (entry as *const ()).addr())
    }

    unsafe fn resume(frame: &Frame, outgoing: *mut Saved) {
        let incoming =
            cooperative::initial(frame.stack, (restore::enter_frame as *const ()).addr());
        unsafe { cooperative::switch(outgoing, &incoming, core::ptr::from_ref(frame).cast()) };
    }

    unsafe fn install(stack: usize, vectors: Vectors) {
        unsafe {
            asm!(
                "msr SP_EL0, {stack}",
                "msr VBAR_EL1, {vector}",
                "isb",
                stack = in(reg) stack,
                vector = in(reg) vectors as *const (),
                options(nostack),
            );
        }
    }

    unsafe fn ordinary_irq_stack() -> Option<usize> {
        let select: usize;
        unsafe { asm!("mrs {}, SPSel", out(reg) select, options(nomem, nostack, preserves_flags)) };
        if select != 1 {
            return None;
        }
        let stack: usize;
        unsafe { asm!("mrs {}, SP_EL0", out(reg) stack, options(nomem, nostack, preserves_flags)) };
        Some(stack)
    }

    unsafe fn maskable() -> bool {
        // On processors without FEAT_NMI these controls are RES0.
        const NMI_CONTROLS: u64 = (1 << 61) | (1 << 62);
        let control: u64;
        unsafe {
            asm!("mrs {}, SCTLR_EL1", out(reg) control, options(nomem, nostack, preserves_flags))
        };
        control & NMI_CONTROLS == 0
    }

    unsafe fn integer_user() -> bool {
        unsafe { user::integer() }
    }
}

unsafe fn sme_ready() -> bool {
    const FA64: u64 = 1 << 63;
    const FA64_ENABLE: u64 = 1 << 31;
    const ZT0_ENABLE: u64 = 1 << 30;
    let (features, controls, state, bytes): (u64, u64, u64, usize);
    unsafe {
        asm!(
            ".arch_extension sme",
            "mrs {}, S3_0_C0_C4_5",
            "mrs {}, S3_0_C1_C2_6",
            "mrs {}, S3_3_C4_C2_2",
            "rdsvl {}, #1",
            out(reg) features, out(reg) controls, out(reg) state, out(reg) bytes,
            options(nomem, nostack, preserves_flags),
        );
    }
    let version = (features >> 56) & 0xf;
    // FA64 permits the complete fixed-width Q and FFR instructions in
    // Streaming mode. SME2 and SME2.1 additionally own ZT0.
    matches!(version, 0..=2)
        && features & FA64 != 0
        && controls & FA64_ENABLE != 0
        && (version == 0 || controls & ZT0_ENABLE != 0)
        && state == 0
        && bytes == 16
}

pub(crate) struct ProfileControls {
    pub(crate) features: u64,
    pub(crate) additional: u64,
    pub(crate) access: usize,
}
impl El1Execution {
    /// # Safety
    /// Read the controls only in the admitted EL1 execution profile.
    pub(crate) unsafe fn profile() -> ProfileControls {
        let (features, additional, access);
        unsafe {
            asm!(
                "mrs {}, ID_AA64PFR0_EL1",
                "mrs {}, ID_AA64PFR1_EL1",
                "mrs {}, CPACR_EL1",
                out(reg) features, out(reg) additional, out(reg) access,
                options(nomem, nostack, preserves_flags),
            )
        };
        ProfileControls {
            features,
            additional,
            access,
        }
    }
    /// # Safety
    /// The live PE has the indicated vector access and instruction support.
    pub(crate) unsafe fn fixed_width(streaming: bool) -> bool {
        let bytes: usize;
        unsafe {
            asm!(
                ".arch_extension sve",
                "rdvl {}, #1",
                out(reg) bytes,
                options(nomem, nostack, preserves_flags),
            );
        }
        bytes == 16 && (!streaming || unsafe { sme_ready() })
    }
}
