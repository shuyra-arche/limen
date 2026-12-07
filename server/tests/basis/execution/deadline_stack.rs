//! Native stack supply and touch measurements for the composed deadline guest.

use core::fmt::Write;
use limen_server::{basis::unit::Stacks, metal::processor::treaty::Stack};

// The composed guest runs the maximum 32-source Arm and native Stop/recovery.
// Its image, not the kernel's default stack profile, pays for both stacks.
const STACK_BYTES: usize = 32 * 1024;
const STACK_MARK: u8 = 0xa7;
static mut UNIT_STACKS: [Stack<STACK_BYTES>; 2] = [const { Stack::new() }; 2];

pub(super) fn supply(stacks: &mut Stacks) {
    // The single original guest calls this before establishment or any entry.
    let resources = unsafe { &mut *(&raw mut UNIT_STACKS) };
    for (index, storage) in resources.iter_mut().enumerate() {
        let range = storage.range();
        for address in range {
            unsafe { (address as *mut u8).write_volatile(STACK_MARK) };
        }
        assert!(stacks.supply(index, storage).is_ok());
    }
}

pub(super) fn report() {
    // The original Units have all been reaped; none of these bytes is active.
    let resources = unsafe { &*(&raw const UNIT_STACKS) };
    let mut console = limen_server::metal::platform::boot::treaty::console().unwrap();
    for (index, storage) in resources.iter().enumerate() {
        let range = storage.range();
        let first_changed = range
            .clone()
            .find(|address| unsafe { (*address as *const u8).read_volatile() } != STACK_MARK)
            .unwrap_or(range.end);
        assert!(
            first_changed > range.start,
            "deadline Unit stack reached its lower bound"
        );
        writeln!(
            console,
            "stack,sign-deadline-unit-{index},budget={STACK_BYTES},touched={},untouched={},painted={STACK_BYTES}",
            range.end - first_changed,
            first_changed - range.start
        )
        .unwrap();
    }
}
