//! Fixed-local native continuation segment, with actual cooperative pauses.

use core::{arch::naked_asm, mem::offset_of};

use crate::metal::processor::{
    executor::riscv64::entry as machine,
    treaty::{
        ProcessorId,
        extension::{Install, NativeSegment, Preservation, Preserve},
        try_current_processor,
    },
};

use super::super::profile;
use super::Component;

/// Native pause returns the actual preservation obligation just settled.
pub type Pause = unsafe extern "C" fn(*mut ()) -> usize;
/// An assembly-only body. The first argument is opaque and may be used
/// only with the supplied Pause entry. The body returns an integer result.
pub type Body = unsafe extern "C" fn(*mut (), Pause, usize) -> usize;

/// Exclusive component material supplied by its current Unit, not part of
/// integer Saved or the dispatcher stack. Its borrow survives each pause.
pub struct Segment<'a> {
    component: &'a Component,
    material: &'a mut [u64],
    body: Body,
    argument: usize,
}

impl<'a> Segment<'a> {
    /// # Safety
    /// Material is the complete valid initial or saved image for the exact
    /// qualified component, including control words. It remains exclusive.
    /// Body is resident trusted assembly: it preserves the integer ABI,
    /// uses only the supplied component, preserves tp/gp and the original
    /// controls and uses Pause (not ordinary Rust) for every yield. It
    /// must keep interrupts masked and must not unwind or abandon the span.
    pub unsafe fn new(
        component: &'a Component,
        material: &'a mut [u64],
        body: Body,
        argument: usize,
    ) -> Option<Self> {
        (material.len() == component.words()).then_some(Self {
            component,
            material,
            body,
            argument,
        })
    }
}

#[repr(C)]
struct Window {
    material: *mut u64,
    words: usize,
    install: Install,
    preserve: Preserve,
    body: Body,
    argument: usize,
    pause: extern "C" fn(*mut (), usize),
    owner: *mut (),
    result: usize,
}

fn preservation(value: usize) -> Option<Preservation> {
    match value {
        value if value == Preservation::Retained as usize => Some(Preservation::Retained),
        value if value == Preservation::Required as usize => Some(Preservation::Required),
        _ => None,
    }
}

extern "C" fn pause<P: FnMut(Preservation)>(owner: *mut (), value: usize) {
    let original = preservation(value).expect("settled native component");
    // Assembly closes the component and never aliases this original closure.
    let pause = unsafe { &mut *owner.cast::<P>() };
    pause(original);
}

// The only native body window and pause boundary below own the installed
// snapshot. Both Rust boundaries run with the original integer profile.
unsafe impl NativeSegment for Segment<'_> {
    fn processor(&self) -> ProcessorId {
        self.component.processor
    }

    unsafe fn run<P: FnMut(Preservation)>(
        &mut self,
        mut suspend: P,
    ) -> Option<(usize, Preservation)> {
        if try_current_processor() != Some(self.component.processor)
            || !profile::integer(machine::status())
        {
            return None;
        }
        let mut window = Window {
            material: self.material.as_mut_ptr(),
            words: self.material.len(),
            install: self.component.install(),
            preserve: self.component.preserve(),
            body: self.body,
            argument: self.argument,
            pause: pause::<P>,
            owner: core::ptr::from_mut(&mut suspend).cast(),
            result: 0,
        };
        let outcome = unsafe { enter(&mut window) };
        preservation(outcome).map(|saved| (window.result, saved))
    }
}

// The native body may call the supplied pause entry repeatedly. The Rust
// caller sees only the integer ABI; no live component crosses its frames.
#[unsafe(naked)]
unsafe extern "C" fn enter(_window: *mut Window) -> usize {
    naked_asm!(
        "addi sp, sp, -16",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "mv s0, a0",
        "ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {install}(s0)",
        "jalr t0",
        "beqz a0, 2f",
        "mv a0, s0",
        "la a1, {pause}",
        "ld a2, {argument}(s0)",
        "ld t0, {body}(s0)",
        "jalr t0",
        "sd a0, {result}(s0)",
        "ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {preserve}(s0)",
        "jalr t0",
        "li t0, {retained}",
        "beq a0, t0, 2f",
        "li t0, {required}",
        "beq a0, t0, 2f",
        // A partial/unknown effect may not return to Rust or release the
        // original occupancy. Enter the independent terminal trap path.
        "unimp",
        "3: j 3b",
        "2: ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 16",
        "ret",
        material = const offset_of!(Window, material),
        words = const offset_of!(Window, words),
        install = const offset_of!(Window, install),
        preserve = const offset_of!(Window, preserve),
        body = const offset_of!(Window, body),
        argument = const offset_of!(Window, argument),
        result = const offset_of!(Window, result),
        pause = sym pause_native,
        retained = const Preservation::Retained as usize,
        required = const Preservation::Required as usize,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn pause_native(_window: *mut ()) -> usize {
    naked_asm!(
        "addi sp, sp, -32",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "mv s0, a0",
        "ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {preserve}(s0)",
        "jalr t0",
        "li t0, {retained}",
        "beq a0, t0, 2f",
        "li t0, {required}",
        "bne a0, t0, 3f",
        "2: sd a0, 16(sp)",
        "mv a1, a0",
        "ld a0, {owner}(s0)",
        "ld t0, {pause}(s0)",
        "jalr t0",
        // The common Unit pause returns only under the checked new
        // occupancy. The original exclusive snapshot remains on its stack.
        "ld a0, {material}(s0)",
        "ld a1, {words}(s0)",
        "ld t0, {install}(s0)",
        "jalr t0",
        "beqz a0, 3f",
        "ld a0, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        "3: unimp",
        "4: j 4b",
        material = const offset_of!(Window, material),
        words = const offset_of!(Window, words),
        install = const offset_of!(Window, install),
        preserve = const offset_of!(Window, preserve),
        pause = const offset_of!(Window, pause),
        owner = const offset_of!(Window, owner),
        retained = const Preservation::Retained as usize,
        required = const Preservation::Required as usize,
    );
}
