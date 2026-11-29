//! Described RISC-V execution extensions and their exact Hart scope.

use super::super::cpu::Cpu;
use crate::metal::platform::description::treaty::devicetree::{Error, NodeId};

mod binding;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum RiscvExtension {
    Integer = 1 << 0,
    MultiplyDivide = 1 << 1,
    Atomic = 1 << 2,
    Float = 1 << 3,
    Double = 1 << 4,
    Compressed = 1 << 5,
    Vector = 1 << 6,
    Csr = 1 << 7,
    InstructionFence = 1 << 8,
    SupervisorTimer = 1 << 9,
}

#[derive(Clone, Copy)]
pub struct RiscvIsa<'a> {
    source: NodeId<'a>,
    extensions: u16,
}

impl<'a> RiscvIsa<'a> {
    /// Decode the RV64I base and execution extensions from a described Hart.
    /// Unknown extension names stay available in the original CPU node.
    pub fn describe(cpu: &Cpu<'_, 'a>) -> Result<Option<Self>, Error> {
        let cpu = cpu.node();
        Ok(binding::extensions(cpu)?.map(|extensions| Self {
            source: cpu.id(),
            extensions,
        }))
    }

    pub fn source(self) -> NodeId<'a> {
        self.source
    }

    pub fn has(self, extension: RiscvExtension) -> bool {
        self.extensions & extension as u16 != 0
    }
}
