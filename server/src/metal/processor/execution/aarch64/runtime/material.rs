//! Permanent native runtime stack.

use core::ops::Range;

use crate::metal::processor::{
    execution::runtime::{Entry, RuntimeTrap},
    treaty::Stack,
};

const STACK_BYTES: usize = 16 * 1024;

/// Permanent IRQ stack for one admitted Executor.
pub(in crate::metal::processor::execution) struct Material {
    pub(super) stack: Stack<STACK_BYTES>,
}

impl RuntimeTrap {
    pub const fn new(entry: Entry) -> Self {
        Self::from_material(
            Material {
                stack: Stack::new(),
            },
            entry,
        )
    }

    pub(in crate::metal::processor) fn stack(&self) -> Range<usize> {
        self.material.stack.range()
    }
}
