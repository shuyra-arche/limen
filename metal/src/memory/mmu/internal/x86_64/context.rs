//! Copyable local CPU translation controls.

/// The raw privileged registers inherited by a new logical processor.
/// This snapshot describes controls without granting installation authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Controls {
    pub cr0: usize,
    pub cr3: usize,
    pub cr4: usize,
    pub efer: u64,
    pub pat: Option<u64>,
}

impl Controls {
    pub fn four_level_untagged(self) -> bool {
        const LA57: usize = 1 << 12;
        const PCIDE: usize = 1 << 17;
        self.cr4 & (LA57 | PCIDE) == 0
    }
}
