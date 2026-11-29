//! Permanent native runtime stack and admitted source range.

use core::ops::Range;

use crate::metal::processor::{
    execution::runtime::{Entry, RuntimeTrap},
    treaty::Stack,
};

const STACK_BYTES: usize = 16 * 1024;

/// The actual supervisor sources admitted by the installed receiver.
#[derive(Clone, Copy)]
pub enum Sources {
    Software,
    Timer,
    Both,
}

impl Sources {
    pub(super) const fn software(self) -> bool {
        matches!(self, Self::Software | Self::Both)
    }

    pub(super) const fn timer(self) -> bool {
        matches!(self, Self::Timer | Self::Both)
    }
}

/// Permanent supervisor trap stack and its original configured sources.
pub(in crate::metal::processor::execution) struct Material {
    pub(super) stack: Stack<STACK_BYTES>,
    pub(super) sources: Sources,
}

impl RuntimeTrap {
    pub const fn new(entry: Entry, sources: Sources) -> Self {
        Self::from_material(
            Material {
                stack: Stack::new(),
                sources,
            },
            entry,
        )
    }

    pub(in crate::metal::processor) fn stack(&self) -> Range<usize> {
        self.material.stack.range()
    }
}
