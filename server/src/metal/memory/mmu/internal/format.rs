//! Native geometry and descriptor rules for owned CPU tables.

use limen_treaty::model::PhysicalAddress;
#[cfg(limen_cooperative)]
use limen_treaty::model::{InternalAddress, InternalRange};

use super::{aarch64, riscv64, x86_64};
use crate::metal::memory::mmu::treaty::{LeafAccess, Memory, Privilege};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableFormat {
    Riscv64(riscv64::format::Format),
    Aarch64(aarch64::format::Format),
    X86_64(x86_64::format::Format),
}

impl TableFormat {
    pub(crate) const fn levels(self) -> usize {
        match self {
            Self::Riscv64(format) => format.levels(),
            Self::Aarch64(_) | Self::X86_64(_) => 4,
        }
    }

    pub(crate) fn branch(self, address: PhysicalAddress) -> Option<u64> {
        match self {
            Self::Riscv64(_) => riscv64::format::Format::branch(address),
            Self::Aarch64(format) => format.branch(address),
            Self::X86_64(format) => format.branch(address, Privilege::Kernel),
        }
    }

    pub(crate) fn matches_branch(self, address: PhysicalAddress, observed: u64) -> bool {
        match self {
            Self::X86_64(format) => format.matches_branch(address, observed),
            _ => self.branch(address) == Some(observed),
        }
    }

    pub(crate) fn leaf(
        self,
        address: PhysicalAddress,
        level: usize,
        access: LeafAccess,
        memory: Memory,
    ) -> Option<u64> {
        match self {
            Self::Riscv64(format) if memory == Memory::Normal => {
                format.leaf(address, level, access)
            }
            Self::Aarch64(format) => format.leaf(address, level, Privilege::Kernel, access, memory),
            Self::X86_64(format) => format.leaf(address, level, Privilege::Kernel, access, memory),
            _ => None,
        }
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn is_canonical_range(self, range: InternalRange) -> bool {
        match self {
            Self::Riscv64(format) => format.is_canonical_range(range),
            Self::Aarch64(format) => format.is_canonical_range(range),
            Self::X86_64(format) => format.is_canonical_range(range),
        }
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn index(self, address: InternalAddress, level: usize) -> Option<usize> {
        match self {
            Self::Riscv64(format) => format.index(address, level),
            Self::Aarch64(format) => format.index(address, level),
            Self::X86_64(format) => format.index(address, level),
        }
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn matches_leaf(self, expected: u64, observed: u64) -> bool {
        match self {
            // This IA-32e profile permits native Accessed/Dirty changes.
            // RISC-V sets A/D eagerly and Arm excludes hardware updates.
            Self::X86_64(format) => format.matches_leaf(expected, observed),
            _ => observed == expected,
        }
    }
}
