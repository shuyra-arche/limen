//! Long-mode startup and terminal entry on the original Image's storage.

pub const INITIAL_APIC_SHIFT: u32 = 24;
pub const IDT_ENTRIES: usize = 256;

/// The packed GDTR and IDTR representation.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct Descriptor {
    pub limit: u16,
    pub base: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(size_of::<Descriptor>() == 10);

/// Opaque storage shared with the native descriptor encoder.
pub type Gate = [u8; 16];
pub type TaskState = [u8; 104];

#[cfg(target_arch = "x86_64")]
mod startup;
#[cfg(target_arch = "x86_64")]
pub use startup::*;
