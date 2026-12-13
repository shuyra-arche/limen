//! Fixed-local native segments and complete multi-group handoff.

use super::layout::{NativeImage, Snapshot, Window};
use core::{mem::MaybeUninit, ops::Range};

use metal::processor::treaty::{
    ProcessorId,
    extension::{NativeSegment, Supply},
    try_current_processor,
};

use super::{Body, Component, Group};
use metal::processor::treaty::{Interrupt, RuntimeTrap};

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

impl Segment<'static> {
    /// Own the actual native segment and its complete resident save areas.
    pub const fn supply(&'static mut self) -> Supply {
        let segment = self;
        let recovery = segment.recovery;
        let processor = segment.first.component.processor;
        let peer = segment.peer;
        unsafe { Supply::from_segment(segment, recovery, processor, peer) }
    }
}

impl Segment<'_> {
    fn processor(&self) -> ProcessorId {
        self.first.component.processor
    }

    /// The interrupt owner has already preserved the interrupted Window.
    /// # Safety
    /// The complete eager image and all calls fit the remaining IRQ stack.
    /// Its body keeps interrupts masked and cannot pause, fault or unwind.
    pub unsafe fn run_interrupt(&mut self, interrupt: &mut Interrupt<'_>) -> Option<usize> {
        if !interrupt.is_current()
            || self.processor() != interrupt.processor()
            || !super::integer()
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
        if unsafe { super::super::segment::enter(&mut window) } == 0 {
            return None;
        }
        self.first.snapshot = unsafe { images[0].assume_init_ref() }.snapshot;
        if let Some(second) = &mut self.second {
            second.snapshot = unsafe { images[1].assume_init_ref() }.snapshot;
        }
        Some(window.result)
    }
}

pub(in crate::processor::execution) extern "C" fn suspend(owner: *mut ()) {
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
        if (processor != self.processor() && self.peer != Some(processor)) || !super::integer() {
            return None;
        }
        if self.uses_first_fault() && !RuntimeTrap::installed() {
            return None;
        }
        unsafe { self.run_window(suspend) }
    }
}
