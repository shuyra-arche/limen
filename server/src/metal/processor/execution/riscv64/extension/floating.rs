//! Floating profile selection for the actual admitted Server component.

use crate::metal::processor::treaty::ProcessorId;

use super::super::execution;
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
            Self::Single => (17, execution().float_single),
            Self::Double => (33, execution().float_double),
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
