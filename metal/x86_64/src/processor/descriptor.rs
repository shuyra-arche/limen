//! Native IDT, TSS and segment descriptor encodings.
use core::mem::offset_of;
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

/// Long-mode task state with the caller's original interrupt stacks.
#[repr(C, packed)]
pub struct TaskState {
    reserved_start: u32,
    privilege: [u64; 3],
    reserved_privilege: u64,
    interrupt: [u64; 7],
    reserved_interrupt: u64,
    reserved_end: u16,
    io_map: u16,
}

impl TaskState {
    pub const fn kernel(interrupt: [u64; 7]) -> Self {
        Self {
            reserved_start: 0,
            privilege: [0; 3],
            reserved_privilege: 0,
            interrupt,
            reserved_interrupt: 0,
            reserved_end: 0,
            io_map: size_of::<Self>() as u16,
        }
    }
}

const _: () = {
    assert!(size_of::<TaskState>() == 104);
    assert!(offset_of!(TaskState, interrupt) == 36);
    assert!(offset_of!(TaskState, io_map) == 102);
};

pub const fn task_descriptor(base: usize) -> [u64; 2] {
    let base = base as u64;
    let limit = size_of::<TaskState>() as u64 - 1;
    let low = limit | ((base & 0x00ff_ffff) << 16) | (0x89 << 40) | (((base >> 24) & 0xff) << 56);
    [low, base >> 32]
}

pub const fn long_kernel_code(descriptor: u64) -> bool {
    const PRESENT: u64 = 1 << 47;
    const CODE: u64 = (1 << 44) | (1 << 43);
    const DPL: u64 = 3 << 45;
    const LONG: u64 = 1 << 53;
    const DEFAULT_SIZE: u64 = 1 << 54;
    descriptor & (PRESENT | CODE | DPL | LONG | DEFAULT_SIZE) == PRESENT | CODE | LONG
}

/// Convert fully initialized packed values to their exact retained images.
pub fn gate(address: usize, selector: u16, ist: u8) -> [u8; 16] {
    // Every field is initialized and the packed layout has no padding.
    unsafe { core::mem::transmute::<Gate, [u8; 16]>(Gate::interrupt(address, selector, ist)) }
}

pub fn task_state(stacks: [u64; 7]) -> [u8; 104] {
    // Every field is initialized and the packed layout has no padding.
    unsafe { core::mem::transmute::<TaskState, [u8; 104]>(TaskState::kernel(stacks)) }
}

#[cfg(test)]
#[path = "../../tests/processor/descriptor.rs"]
mod tests;
