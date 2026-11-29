//! Instruction capabilities described by the actual CPUID leaf one fields.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum X86Extension {
    Fxsave,
    Sse,
    Sse2,
    Xsave,
}

/// A supplied feature description does not establish control-register access.
#[derive(Clone, Copy)]
pub struct X86Isa {
    ecx: u32,
    edx: u32,
}

impl X86Isa {
    pub const fn from_leaf_one(ecx: u32, edx: u32) -> Self {
        Self { ecx, edx }
    }

    pub const fn has(self, extension: X86Extension) -> bool {
        match extension {
            X86Extension::Fxsave => self.edx & (1 << 24) != 0,
            X86Extension::Sse => self.edx & (1 << 25) != 0,
            X86Extension::Sse2 => self.edx & (1 << 26) != 0,
            X86Extension::Xsave => self.ecx & (1 << 26) != 0,
        }
    }
}
