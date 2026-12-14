//! Floating profile selection for the actual admitted Metal component.

use metal::processor::treaty::ProcessorId;

use super::super::floating;
use super::{Component, Group};

/// The actual floating register width, not the instruction's operand width.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Floating {
    Single,
    Double,
}

impl Floating {
    pub(super) fn component(self, processor: ProcessorId) -> Component {
        let (words, registers) = match self {
            Self::Single => (floating::SINGLE_WORDS, floating::SINGLE),
            Self::Double => (floating::DOUBLE_WORDS, floating::DOUBLE),
        };
        Component {
            group: Group::Floating,
            processor,
            words,
            initialize: registers.initialize,
            install: registers.install,
            preserve: registers.preserve,
        }
    }
}
