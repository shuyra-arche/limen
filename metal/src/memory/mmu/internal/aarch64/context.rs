//! Copyable local CPU translation controls.

/// Actual EL1 translation registers, also inherited at secondary startup.
/// This snapshot describes controls without granting installation authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    pub mair: u64,
    pub tcr: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub sctlr: u64,
}
