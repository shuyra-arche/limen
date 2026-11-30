//! Publication of privately initialized Normal RAM for later instruction fetch.

use core::{arch::asm, mem::MaybeUninit};

pub(crate) fn publish_image(bytes: &[MaybeUninit<u8>]) {
    let ctr: usize;
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack)) };
    let line = 4 << ((ctr >> 16) & 15);
    let range = bytes.as_ptr_range();
    for address in ((range.start.addr() & !(line - 1))..range.end.addr()).step_by(line) {
        unsafe { asm!("dc cvau, {}", in(reg) address, options(nostack)) };
    }
    unsafe { asm!("dsb ish", options(nostack)) };
}
