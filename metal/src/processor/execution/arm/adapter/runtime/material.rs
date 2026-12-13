//! Permanent native runtime stack.

use core::ops::Range;

use crate::processor::{
    execution::runtime::{Entry, RuntimeTrap},
    treaty::Stack,
};

use crate::processor::treaty::stack::TRAP as STACK_BYTES;

/// Permanent IRQ stack for one admitted Executor.
#[repr(C)]
pub(in crate::processor::execution) struct Material {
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

    pub(in crate::processor) fn stack(&self) -> Range<usize> {
        self.material.stack.range()
    }
}
