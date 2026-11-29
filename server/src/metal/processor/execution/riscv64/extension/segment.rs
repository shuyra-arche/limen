//! Fixed-local native segments and complete multi-group handoff.

use core::{
    arch::naked_asm,
    mem::{MaybeUninit, offset_of, size_of},
    ops::Range,
};

use crate::metal::processor::{
    description::riscv64::status::{EXTENSION_MASK, SIE, WRITABLE_EXTENSIONS},
    executor::{
        local,
        riscv64::{entry as machine, local::EXTENSION_WINDOW},
    },
    treaty::{
        ProcessorId,
        extension::{Install, NativeSegment, Preservation, Preserve, Supply},
        try_current_processor,
    },
};

use super::super::profile;
use super::{Component, Group, Initialize};

/// Native pause reports each group's settled obligation in order, using
/// one nibble per admitted group (the first occupies the low nibble).
pub type Pause = unsafe extern "C" fn(*mut ()) -> usize;
pub type Body = unsafe extern "C" fn(*mut (), Pause, usize) -> usize;

/// One exact native component and its independent, exclusive save area.
pub struct Image<'a> {
    component: Component,
    material: &'a mut [u64],
    first_use: usize,
    snapshot: Snapshot,
}

impl<'a> Image<'a> {
    /// # Safety
    /// The material is mapped, writable and exclusively supplied for the
    /// complete qualified native shape. It remains so for this image.
    pub unsafe fn new(component: Component, material: &'a mut [u64]) -> Option<Self> {
        (material.len() == component.words()).then_some(Self {
            component,
            material,
            first_use: 0,
            snapshot: Snapshot::Material,
        })
    }

    /// Defer opening this group until its first trusted instruction traps.
    ///
    /// # Safety
    /// The immutable code at `pc` is the body's only possible first use
    /// of this group. It is a supported instruction whose illegal-instruction
    /// trap at this site can only be caused by this group being disabled.
    /// The site and its operands are valid independently of extension access.
    pub unsafe fn with_first_use(mut self, pc: usize) -> Option<Self> {
        if pc == 0 || !pc.is_multiple_of(2) {
            return None;
        }
        self.first_use = pc;
        self.snapshot = Snapshot::Absent;
        Some(self)
    }

    fn native(&mut self) -> NativeImage {
        NativeImage {
            material: self.material.as_mut_ptr(),
            words: self.material.len(),
            mask: self.component.group.mask(),
            initialize: self.component.initialize,
            install: self.component.install(),
            preserve: self.component.preserve(),
            first_use: self.first_use,
            snapshot: self.snapshot,
        }
    }

    fn reset(&mut self) {
        if self.first_use == 0 {
            self.material.fill(0);
            self.snapshot = Snapshot::Material;
        } else {
            self.snapshot = Snapshot::Absent;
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
    peer: Option<ProcessorId>,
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
                || first.component.processor != next.component.processor
                || (first.first_use != 0 && first.first_use == next.first_use))
        {
            return None;
        }
        Some(Self {
            first,
            second,
            body,
            argument,
            recovery: None,
            peer: None,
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
        if self.peer.is_some()
            || span.is_empty()
            || !span.start.is_multiple_of(2)
            || !span.end.is_multiple_of(2)
        {
            return None;
        }
        self.recovery = Some((span.start, span.end));
        Some(self)
    }

    /// Permit masked cooperative handoff to a second qualified RV64 Hart.
    /// Both Harts must have observed the same complete floating shape.
    ///
    /// # Safety
    /// The peer capability came from the actual destination. The ordinary
    /// entry, native body, stack and arguments may move between these Harts.
    /// Across Pause the body retains no borrowed Hart-local state, never
    /// caches its old tp, and leaves hardware authority with its save image.
    pub unsafe fn with_floating_peer(mut self, peer: Component) -> Option<Self> {
        let original = &self.first.component;
        if original.group != Group::Floating
            || peer.group != Group::Floating
            || original.words != peer.words
            || original.processor == peer.processor
            || self.second.is_some()
            || self.recovery.is_some()
            || self.uses_first_fault()
        {
            return None;
        }
        self.peer = Some(peer.processor);
        Some(self)
    }
}

impl Supply {
    /// Own the actual native segment and its complete resident save areas.
    pub const fn new(segment: &'static mut Segment<'static>) -> Self {
        let recovery = segment.recovery;
        let processor = segment.first.component.processor;
        let peer = segment.peer;
        Self::from_segment(segment, recovery, processor, peer)
    }
}

impl Segment<'_> {
    fn processor(&self) -> ProcessorId {
        self.first.component.processor
    }

    /// The interrupt owner has already preserved the interrupted Window.
    pub(in crate::metal::processor::execution::riscv64) unsafe fn run_interrupt(
        &mut self,
        processor: ProcessorId,
    ) -> Option<usize> {
        if self.processor() != processor
            || !profile::integer(machine::status())
            || self.recovery.is_some()
            || self.peer.is_some()
            || self.uses_first_fault()
        {
            return None;
        }
        self.reset();
        unsafe { self.run_window(&mut || panic!("native interrupt segment cannot pause")) }
    }

    fn uses_first_fault(&self) -> bool {
        self.first.first_use != 0
            || self
                .second
                .as_ref()
                .is_some_and(|second| second.first_use != 0)
    }

    // Caller qualified either the ordinary Unit or the masked original
    // interrupt. Every return hands back an empty resident slot.
    unsafe fn run_window(&mut self, mut suspend: &mut dyn FnMut()) -> Option<usize> {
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
            images: images.as_mut_ptr().cast(),
            count,
            body: self.body,
            argument: self.argument,
            owner: core::ptr::from_mut(&mut suspend).cast(),
            result: 0,
            irq_start,
            irq_end,
        };
        if unsafe { enter(&mut window) } == 0 {
            return None;
        }
        self.first.snapshot = unsafe { images[0].assume_init_ref() }.snapshot;
        if let Some(second) = &mut self.second {
            second.snapshot = unsafe { images[1].assume_init_ref() }.snapshot;
        }
        Some(window.result)
    }
}

#[repr(C)]
struct NativeImage {
    material: *mut u64,
    words: usize,
    mask: usize,
    initialize: Initialize,
    install: Install,
    preserve: Preserve,
    first_use: usize,
    snapshot: Snapshot,
}

/// The authoritative saved form, independent of the hardware's FS/VS bits.
#[repr(usize)]
#[derive(Clone, Copy)]
enum Snapshot {
    Absent = 1,
    Initial = 2,
    Material = 3,
}

#[repr(C)]
struct Window {
    images: *mut NativeImage,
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
    fn reset(&mut self) {
        self.first.reset();
        if let Some(second) = &mut self.second {
            second.reset();
        }
    }

    unsafe fn run(&mut self, suspend: &mut dyn FnMut()) -> Option<usize> {
        let processor = try_current_processor()?;
        if (processor != self.processor() && self.peer != Some(processor))
            || !profile::integer(machine::status())
        {
            return None;
        }
        if self.uses_first_fault() && local::ordinary_local()?.runtime().is_none() {
            return None;
        }
        unsafe { self.run_window(suspend) }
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
        "2: ld t0, {snapshot}(s0)",
        "li t1, {absent}",
        "beq t0, t1, 1f",
        "li t1, {initial}",
        "beq t0, t1, 8f",
        "ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {install}(s0)",
        "jalr t0",
        "j 9f",
        "8: ld a0, {words}(s0)",
        "ld t0, {initialize}(s0)",
        "jalr t0",
        "9:",
        "bnez a0, 3f",
        // Only rejection of the first install can be effect-free.
        "beqz s2, 4f",
        "unimp",
        "5: j 5b",
        "3: addi s2, s2, 1",
        "1: addi s0, s0, {stride}",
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
        snapshot = const offset_of!(NativeImage, snapshot),
        initialize = const offset_of!(NativeImage, initialize),
        install = const offset_of!(NativeImage, install),
        stride = const size_of::<NativeImage>(),
        absent = const Snapshot::Absent as usize,
        initial = const Snapshot::Initial as usize,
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
        "sd s4, 40(sp)",
        "ld s0, {images}(a0)",
        "ld s1, {count}(a0)",
        "li s2, 0",
        "li s3, 0",
        "2: ld s4, {snapshot}(s0)",
        "li t0, {absent_state}",
        "beq s4, t0, 8f",
        "ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {preserve}(s0)",
        "jalr t0",
        "li t0, {retained}",
        "beq a0, t0, 7f",
        "li t0, {required}",
        "bne a0, t0, 4f",
        "li t0, {material_state}",
        "sd t0, {snapshot}(s0)",
        "j 3f",
        "7: li t0, {initial_state}",
        "bne s4, t0, 3f",
        "li a0, {initial}",
        "j 3f",
        // Absent comes only from this Window's never-opened group. The
        // physical access must still be disabled and material is untouched.
        "8: csrr t0, sstatus",
        "ld t1, {mask}(s0)",
        "and t0, t0, t1",
        "bnez t0, 4f",
        "li a0, {absent}",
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
        "ld s4, 40(sp)",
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
        mask = const offset_of!(NativeImage, mask),
        snapshot = const offset_of!(NativeImage, snapshot),
        preserve = const offset_of!(NativeImage, preserve),
        stride = const size_of::<NativeImage>(),
        closed = const EXTENSION_MASK | SIE,
        retained = const Preservation::Retained as usize,
        required = const Preservation::Required as usize,
        absent = const Preservation::Absent as usize,
        initial = const Preservation::Initial as usize,
        absent_state = const Snapshot::Absent as usize,
        initial_state = const Snapshot::Initial as usize,
        material_state = const Snapshot::Material as usize,
    );
}

/// The original S-mode illegal instruction can open only the matching,
/// never-opened native group. The outer trap prefix owns PC retry and GPRs.
#[unsafe(naked)]
pub(in crate::metal::processor::execution::riscv64) unsafe extern "C" fn first_use(
    _window: *mut (),
    _pc: usize,
) -> usize {
    naked_asm!(
        "beqz a1, 4f",
        "csrr t0, sstatus",
        "li t1, {forbidden}",
        "and t1, t0, t1",
        "bnez t1, 4f",
        "ld t1, {images}(a0)",
        "ld t2, {count}(a0)",
        "2: ld t3, {site}(t1)",
        "beq t3, a1, 3f",
        "addi t1, t1, {stride}",
        "addi t2, t2, -1",
        "bnez t2, 2b",
        "j 4f",
        "3: ld t2, {snapshot}(t1)",
        "li t3, {absent}",
        "bne t2, t3, 4f",
        "ld t2, {mask}(t1)",
        "and t0, t0, t2",
        "bnez t0, 4f",
        "addi sp, sp, -16",
        "sd ra, 0(sp)",
        "sd t1, 8(sp)",
        "ld a0, {words}(t1)",
        "ld t0, {initialize}(t1)",
        "jalr t0",
        "beqz a0, 5f",
        "ld t1, 8(sp)",
        "li t0, {initial}",
        "sd t0, {snapshot}(t1)",
        "5: ld ra, 0(sp)",
        "addi sp, sp, 16",
        "ret",
        "4: li a0, 0",
        "ret",
        forbidden = const (EXTENSION_MASK & !WRITABLE_EXTENSIONS) | SIE,
        images = const offset_of!(Window, images),
        count = const offset_of!(Window, count),
        site = const offset_of!(NativeImage, first_use),
        stride = const size_of::<NativeImage>(),
        snapshot = const offset_of!(NativeImage, snapshot),
        mask = const offset_of!(NativeImage, mask),
        words = const offset_of!(NativeImage, words),
        initialize = const offset_of!(NativeImage, initialize),
        absent = const Snapshot::Absent as usize,
        initial = const Snapshot::Initial as usize,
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
