//! Native EL1 translation register operations for Arm.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct El1Controls {
    pub mair: u64,
    pub tcr: u64,
    pub ttbr0: u64,
    pub ttbr1: u64,
    pub sctlr: u64,
}

/// Original upper-half transfer code, independent stack and vectors.
#[derive(Clone, Copy)]
pub struct LowerPath {
    pub entry: usize,
    pub stack_top: usize,
    pub vector: usize,
}

/// EL1 readback and the original high transition code for startup.
///
/// # Safety
/// Supply the actual live controls and the immutable code used by this installation.
pub unsafe trait El1Registers {
    /// # Safety
    /// The caller holds a privileged EL1 observation scope.
    unsafe fn controls() -> El1Controls;

    /// Return the relocation-free instruction bytes for Lower replacement
    /// on independently retained Upper code, stack and vector mappings.
    fn boot_lower_code() -> &'static [u8];
}

pub struct El1Operations {
    pub controls: unsafe fn() -> El1Controls,
    pub boot_lower_code: fn() -> &'static [u8],
}

impl El1Operations {
    pub const fn new<R: El1Registers>() -> Self {
        Self {
            controls: R::controls,
            boot_lower_code: R::boot_lower_code,
        }
    }
}
