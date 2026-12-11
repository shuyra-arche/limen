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

/// One machine interrupt gate. The table and stack remain owned by the caller.
#[repr(C, packed)]
pub struct Gate {
    offset_low: u16,
    selector: u16,
    ist: u8,
    attributes: u8,
    offset_middle: u16,
    offset_high: u32,
    reserved: u32,
}

impl Gate {
    pub const fn interrupt(address: usize, selector: u16, ist: u8) -> Self {
        Self {
            offset_low: address as u16,
            selector,
            ist,
            attributes: 0x8e,
            offset_middle: (address >> 16) as u16,
            offset_high: ((address as u64) >> 32) as u32,
            reserved: 0,
        }
    }
}

const _: () = assert!(size_of::<Gate>() == 16);

#[cfg(target_arch = "x86_64")]
mod startup;
#[cfg(target_arch = "x86_64")]
pub use startup::*;
