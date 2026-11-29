//! Fixed-local native segments and complete multi-group handoff.

use core::{
    arch::naked_asm,
    mem::{MaybeUninit, offset_of, size_of},
    ops::Range,
};

use crate::metal::processor::{
    description::riscv64::status::{EXTENSION_MASK, SIE},
    executor::riscv64::{entry as machine, local::EXTENSION_WINDOW},
    treaty::{
        ProcessorId,
        extension::{Install, NativeSegment, Preservation, Preserve, Supply},
        try_current_processor,
    },
};

use super::super::profile;
use super::{Component, Group};

/// Native pause reports each group's settled obligation in order, using
/// one nibble per admitted group (the first occupies the low nibble).
pub type Pause = unsafe extern "C" fn(*mut ()) -> usize;
pub type Body = unsafe extern "C" fn(*mut (), Pause, usize) -> usize;

/// One exact native component and its independent, exclusive save area.
pub struct Image<'a> {
    component: Component,
    material: &'a mut [u64],
}

impl<'a> Image<'a> {
    /// # Safety
    /// The material is mapped, writable and exclusively supplied for the
    /// complete qualified native shape. It remains so for this image.
    pub unsafe fn new(component: Component, material: &'a mut [u64]) -> Option<Self> {
        (material.len() == component.words()).then_some(Self {
            component,
            material,
        })
    }

    fn native(&mut self) -> NativeImage {
        NativeImage {
            material: self.material.as_mut_ptr(),
            words: self.material.len(),
            install: self.component.install(),
            preserve: self.component.preserve(),
        }
    }
}

/// The actual admitted groups. Two images must be Floating then Vector;
/// no duplicate/overlapping register file may be admitted twice.
pub struct Segment<'a> {
    first: Image<'a>,
    second: Option<Image<'a>>,
    body: Body,
    argument: usize,
    recovery: Option<(usize, usize)>,
}

impl<'a> Segment<'a> {
    /// # Safety
    /// The body is trusted resident assembly with the integer ABI, uses
    /// only the admitted groups and preserves the original local controls,
    /// gp/tp, and mask. It uses only the supplied Pause for every yield.
    /// It may not abandon the span, unwind, or call ordinary Rust.
    pub unsafe fn new(
        first: Image<'a>,
        second: Option<Image<'a>>,
        body: Body,
        argument: usize,
    ) -> Option<Self> {
        if let Some(next) = &second
            && (first.component.group != Group::Floating
                || next.component.group != Group::Vector
                || first.component.processor != next.component.processor)
        {
            return None;
        }
        Some(Self {
            first,
            second,
            body,
            argument,
            recovery: None,
        })
    }

    /// Permit actual recoverable IRQs in the exact trusted native span.
    /// # Safety
    /// Every dynamic execution at these PCs can be suspended and resumed.
    /// Only this span may enable ordinary interrupts; all exits and Pause
    /// calls mask them first. Maintain the trusted local register, stack
    /// alignment and space for the native restore prefix. The segment and
    /// its original mapping/stack remain valid through every suspension.
    pub unsafe fn with_recovery(mut self, span: Range<usize>) -> Option<Self> {
        if span.is_empty() || !span.start.is_multiple_of(2) || !span.end.is_multiple_of(2) {
            return None;
        }
        self.recovery = Some((span.start, span.end));
        Some(self)
    }
}

impl Supply {
    /// Own the actual native segment and its complete resident save areas.
    pub const fn new(segment: &'static mut Segment<'static>) -> Self {
        let recovery = segment.recovery;
        Self::from_segment(segment, recovery)
    }
}

#[repr(C)]
struct NativeImage {
    material: *mut u64,
    words: usize,
    install: Install,
    preserve: Preserve,
}

#[repr(C)]
struct Window {
    images: *const NativeImage,
    count: usize,
    body: Body,
    argument: usize,
    owner: *mut (),
    result: usize,
    irq_start: usize,
    irq_end: usize,
}

pub(in crate::metal::processor::execution::riscv64) const IRQ_START: usize =
    offset_of!(Window, irq_start);
pub(in crate::metal::processor::execution::riscv64) const IRQ_END: usize =
    offset_of!(Window, irq_end);

extern "C" fn pause(owner: *mut ()) {
    // The complete native group set is closed. The original Rust fat
    // reference itself remains in the suspended caller's live frame.
    let callback = unsafe { &mut *owner.cast::<&mut dyn FnMut()>() };
    callback();
}

// Every live native component is settled before the ordinary callback;
// the only restore after a pause is the original exact material set.
unsafe impl NativeSegment for Segment<'_> {
    fn processor(&self) -> ProcessorId {
        self.first.component.processor
    }

    fn reset(&mut self) {
        // Defined initial images: raw zero FP bits and FCSR; V has
        // vl/vtype/vstart/vcsr and all register bytes zero.
        self.first.material.fill(0);
        if let Some(second) = &mut self.second {
            second.material.fill(0);
        }
    }

    unsafe fn run(&mut self, mut suspend: &mut dyn FnMut()) -> Option<usize> {
        if try_current_processor() != Some(self.processor()) || !profile::integer(machine::status())
        {
            return None;
        }
        let mut images = [MaybeUninit::uninit(), MaybeUninit::uninit()];
        images[0].write(self.first.native());
        let count = if let Some(second) = &mut self.second {
            images[1].write(second.native());
            2
        } else {
            1
        };
        let (irq_start, irq_end) = self.recovery.unwrap_or((0, 0));
        let mut window = Window {
            images: images.as_ptr().cast(),
            count,
            body: self.body,
            argument: self.argument,
            owner: core::ptr::from_mut(&mut suspend).cast(),
            result: 0,
            irq_start,
            irq_end,
        };
        (unsafe { enter(&mut window) } != 0).then_some(window.result)
    }
}

#[unsafe(naked)]
pub(in crate::metal::processor::execution::riscv64) unsafe extern "C" fn install_all(
    _window: *mut (),
) -> usize {
    naked_asm!(
        // The original local slot must be empty before any new hardware
        // effect. Publish only after every group has been installed.
        "beqz tp, 6f",
        "ld t0, {resident}(tp)",
        "bnez t0, 6f",
        "addi sp, sp, -48",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "sd a0, 32(sp)",
        "ld s0, {images}(a0)",
        "ld s1, {count}(a0)",
        "li s2, 0",
        "2: ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {install}(s0)",
        "jalr t0",
        "bnez a0, 3f",
        // Only rejection of the first install can be effect-free.
        "beqz s2, 4f",
        "unimp",
        "5: j 5b",
        "3: addi s2, s2, 1",
        "addi s0, s0, {stride}",
        "addi s1, s1, -1",
        "bnez s1, 2b",
        "ld t0, 32(sp)",
        "sd t0, {resident}(tp)",
        "li a0, 1",
        "4: ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 48",
        "ret",
        "6: unimp",
        "7: j 7b",
        resident = const EXTENSION_WINDOW,
        images = const offset_of!(Window, images),
        count = const offset_of!(Window, count),
        material = const offset_of!(NativeImage, material),
        words = const offset_of!(NativeImage, words),
        install = const offset_of!(NativeImage, install),
        stride = const size_of::<NativeImage>(),
    );
}

#[unsafe(naked)]
pub(in crate::metal::processor::execution::riscv64) unsafe extern "C" fn preserve_all(
    _window: *mut (),
) -> usize {
    naked_asm!(
        "beqz tp, 4f",
        "ld t0, {resident}(tp)",
        "beqz a0, 4f",
        "bne a0, t0, 4f",
        "addi sp, sp, -48",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "sd s2, 24(sp)",
        "sd s3, 32(sp)",
        "ld s0, {images}(a0)",
        "ld s1, {count}(a0)",
        "li s2, 0",
        "li s3, 0",
        "2: ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {preserve}(s0)",
        "jalr t0",
        "li t0, {retained}",
        "beq a0, t0, 3f",
        "li t0, {required}",
        "bne a0, t0, 4f",
        "3: sll t0, a0, s3",
        "or s2, s2, t0",
        "addi s3, s3, 4",
        "addi s0, s0, {stride}",
        "addi s1, s1, -1",
        "bnez s1, 2b",
        // No ordinary Rust call is legal until all extension access
        // and ordinary interrupt delivery are actually closed.
        "csrr t0, sstatus",
        "li t1, {closed}",
        "and t0, t0, t1",
        "bnez t0, 4f",
        // At this point the exact complete snapshot is authoritative.
        // A suspended frame retains its original Window independently.
        "sd zero, {resident}(tp)",
        "mv a0, s2",
        "ld s3, 32(sp)",
        "ld s2, 24(sp)",
        "ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 48",
        "ret",
        "4: unimp",
        "5: j 5b",
        resident = const EXTENSION_WINDOW,
        images = const offset_of!(Window, images),
        count = const offset_of!(Window, count),
        material = const offset_of!(NativeImage, material),
        words = const offset_of!(NativeImage, words),
        preserve = const offset_of!(NativeImage, preserve),
        stride = const size_of::<NativeImage>(),
        closed = const EXTENSION_MASK | SIE,
        retained = const Preservation::Retained as usize,
        required = const Preservation::Required as usize,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn enter(_window: *mut Window) -> usize {
    naked_asm!(
        "addi sp, sp, -16",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "mv s0, a0",
        "call {install}",
        "beqz a0, 2f",
        "mv a0, s0",
        "la a1, {pause}",
        "ld a2, {argument}(s0)",
        "ld t0, {body}(s0)",
        "jalr t0",
        "sd a0, {result}(s0)",
        "mv a0, s0",
        "call {preserve}",
        "2: ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 16",
        "ret",
        install = sym install_all,
        preserve = sym preserve_all,
        body = const offset_of!(Window, body),
        argument = const offset_of!(Window, argument),
        result = const offset_of!(Window, result),
        pause = sym pause_native,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn pause_native(_window: *mut ()) -> usize {
    naked_asm!(
        "addi sp, sp, -32",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "mv s0, a0",
        "call {preserve}",
        "sd a0, 16(sp)",
        "ld a0, {owner}(s0)",
        "call {pause}",
        // Only a new checked occupancy may return from the callback.
        "mv a0, s0",
        "call {install}",
        "beqz a0, 3f",
        "ld a0, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        "3: unimp",
        "4: j 4b",
        install = sym install_all,
        preserve = sym preserve_all,
        pause = sym pause,
        owner = const offset_of!(Window, owner),
    );
}
