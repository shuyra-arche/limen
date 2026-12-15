//! Layouts for native extension transfers on the owner's original storage.

pub type Pause = unsafe extern "C" fn(*mut ()) -> usize;
pub type Body = unsafe extern "C" fn(*mut (), Pause, usize) -> usize;
pub type Initialize = unsafe extern "C" fn(usize) -> usize;

/// The caller supplies the exact material and word count on a qualified
/// hart. Installation changes all of that group's registers, including
/// callee-saved ones. Call it only from the corresponding machine boundary.
pub type Install = unsafe extern "C" fn(*const u64, usize) -> usize;

/// Write back the group's actual state as required and close access. Zero
/// leaves its preservation obligation unsettled.
pub type Preserve = unsafe extern "C" fn(*mut u64, usize) -> usize;

/// One group's native result. Zero is rejection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Preservation {
    Absent = 1,
    Initial = 2,
    Retained = 3,
    Required = 4,
}

#[derive(Clone, Copy)]
pub struct Registers {
    pub initialize: Initialize,
    pub install: Install,
    pub preserve: Preserve,
}

#[repr(usize)]
pub enum Snapshot {
    Absent = 1,
    Initial = 2,
    Material = 3,
}

#[repr(C)]
pub struct NativeImage<'image> {
    pub material: *mut u64,
    pub words: usize,
    pub mask: usize,
    pub initialize: Initialize,
    pub install: Install,
    pub preserve: Preserve,
    pub first_use: usize,
    // Only this Window can advance the owner's state through first use,
    // preservation and reinstallation, including across a suspended IRQ.
    pub snapshot: &'image mut Snapshot,
}

#[repr(C)]
pub struct Window<'image> {
    pub images: *mut NativeImage<'image>,
    pub count: usize,
    pub body: Body,
    pub argument: usize,
    pub owner: *mut (),
    pub result: usize,
    pub irq_start: usize,
    pub irq_end: usize,
}
