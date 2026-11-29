//! Native ordinary and asynchronous save shapes and their exact restoration.

use core::{
    arch::naked_asm,
    mem::{offset_of, size_of},
    ops::Range,
};

use crate::metal::processor::{
    description::x86_64::status,
    treaty::execution::{NativeFrame, NativeSwitch},
};

use super::{
    cooperative,
    profile::{AVX_XCR0, AVX_XSAVE_BYTES},
};

pub(super) const FXSAVE_BYTES: usize = 512;
const DISPATCHER_FLAGS: usize = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 16);

#[repr(C, align(16))]
pub(in crate::metal::processor::execution) struct Saved {
    pub(super) resume: usize,
    pub(super) stack: usize,
    pub(super) preserved: [usize; 8],
    pub(super) floating: [u8; 512],
}

unsafe impl NativeSwitch for Saved {
    const EMPTY: Self = Self {
        resume: 0,
        stack: 0,
        preserved: [0; 8],
        floating: {
            let mut bytes = [0; 512];
            // Architectural initial x87 control word and MXCSR. Empty x87
            // tags and zero register bytes form a valid FXSAVE image.
            bytes[0] = 0x7f;
            bytes[1] = 0x03;
            bytes[24] = 0x80;
            bytes[25] = 0x1f;
            bytes
        },
    };

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self {
        let mut saved = Self {
            resume: (first as *const ()).addr(),
            stack,
            ..Self::EMPTY
        };
        saved.preserved[4] = (entry as *const ()).addr();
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
    /// Jump directly from the ordinary switch to a call-free native frame
    /// restore. No call frame is written below an asynchronously saved RSP.
    fn frame_entry(stack: usize, entry: extern "win64" fn(*const ()) -> !) -> Self {
        Self {
            resume: (entry as *const ()).addr(),
            stack,
            ..Self::EMPTY
        }
    }

    /// Rebuild the original dispatcher ABI continuation in a native IRQ
    /// frame. Integer slots follow the actual IRQ push order.
    fn return_address(
        &self,
        registers: &mut [usize; 15],
        floating: &mut [u8],
        stack: &mut usize,
    ) -> usize {
        *registers = [0; 15];
        for (slot, value) in [11, 10, 8, 9, 3, 2, 1, 0].into_iter().zip(self.preserved) {
            registers[slot] = value;
        }
        floating.copy_from_slice(&self.floating);
        *stack = self.stack;
        self.resume
    }
}

const _: () = {
    assert!(size_of::<Saved>() == 592);
    assert!(offset_of!(Saved, floating).is_multiple_of(16));
};

/// The first entry has an aligned unused stack. Supply Win64 home space
/// before a real call; the Rust stub invokes the target's actual C ABI.
#[unsafe(naked)]
unsafe extern "win64" fn first() -> ! {
    naked_asm!(
        "sub rsp, 32",
        "mov rdx, r12",
        "call {launch}",
        "ud2",
        launch = sym launch,
    )
}

pub(super) extern "win64" fn launch(
    argument: *const (),
    entry: extern "C" fn(*const ()) -> !,
) -> ! {
    entry(argument)
}

// A standard XSAVE area requires 64-byte alignment. The legacy profile
// uses its first 512 bytes. The rest supports exactly YMM_Hi128 and the
// standard header; no other xstate component has space or access here.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub(in crate::metal::processor::execution) struct Frame {
    pub(super) floating: [u8; AVX_XSAVE_BYTES],
    pub(super) registers: [usize; 15],
    pub(super) rip: usize,
    pub(super) cs: usize,
    pub(super) flags: usize,
    pub(super) rsp: usize,
    pub(super) ss: usize,
    pub(super) wide: usize,
}

const _: () = {
    assert!(offset_of!(Frame, registers) == AVX_XSAVE_BYTES);
    assert!(offset_of!(Frame, wide) == AVX_XSAVE_BYTES + 20 * size_of::<usize>());
    assert!(size_of::<Frame>().is_multiple_of(64));
};

unsafe impl NativeFrame for Frame {
    type Saved = Saved;

    fn valid_for(&self, span: &Range<usize>) -> bool {
        let flags = status::Flags::from_bits(self.flags);
        status::CodeSelector::from_bits(self.cs as u16).ring_zero()
            && !flags.nested_task()
            && !flags.virtual_8086()
            && !flags.trap_enabled()
            && self.rsp != 0
            && span.contains(&self.rip)
    }

    unsafe fn return_to(&mut self, saved: &Self::Saved) {
        self.rip = saved.return_address(
            &mut self.registers,
            &mut self.floating[..FXSAVE_BYTES],
            &mut self.rsp,
        );
        if self.wide != 0 {
            self.floating[FXSAVE_BYTES..].fill(0);
            // The dispatcher came through the ordinary ABI. Its base
            // FXSAVE is valid and all upper vector lanes start anew.
            self.floating[FXSAVE_BYTES] = 0b11;
        }
        self.flags &= !DISPATCHER_FLAGS;
    }

    unsafe fn resume(&self, outgoing: *mut Self::Saved) {
        let incoming = Saved::frame_entry(self.rsp, enter_frame);
        unsafe { Saved::switch(outgoing, &incoming, core::ptr::from_ref(self).cast()) };
    }
}

/// Both an IRQ return and a retained-frame resume enter with the exact
/// aligned image in RCX. IRETQ restores the original SS:RSP and flags.
#[unsafe(naked)]
pub(super) extern "win64" fn enter_frame(_frame: *const ()) -> ! {
    naked_asm!(
        "mov rsp, rcx",
        "cmp qword ptr [rsp + {wide}], 0",
        "je 2f",
        "mov eax, {avx_xcr0}",
        "xor edx, edx",
        "xrstor64 [rsp]",
        "jmp 3f",
        "2: fxrstor64 [rsp]",
        "3: add rsp, {xstate}",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdi",
        "pop rsi",
        "pop rbp",
        "pop rbx",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "iretq",
        xstate = const AVX_XSAVE_BYTES,
        wide = const offset_of!(Frame, wide),
        avx_xcr0 = const AVX_XCR0,
    );
}
