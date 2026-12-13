//! RISC-V supervisor interrupt and Sstc register operations.

use super::supervisor::Cause;

/// The live local interrupt registers of the executing hart.
///
/// # Safety
/// Operations must observe or change only the current hart and preserve
/// the selected supervisor CSR semantics and native ordering.
pub unsafe trait SupervisorRegisters {
    /// One bit of the actual enable and pending registers for this line.
    fn mask(cause: Cause) -> usize;
    /// Decode only the supervisor interrupts represented by this provider.
    fn decode(raw: usize) -> Option<Cause>;

    /// # Safety
    /// The current context can observe its admitted supervisor lines.
    unsafe fn enabled() -> usize;

    /// # Safety
    /// The caller exclusively owns the supervisor lines in the supplied mask.
    unsafe fn set_enabled(mask: usize, enabled: bool);

    /// # Safety
    /// The current context can observe its pending supervisor lines.
    unsafe fn pending() -> usize;

    /// # Safety
    /// The caller owns the original local supervisor software interrupt.
    unsafe fn clear_software();

    /// # Safety
    /// The current hart grants access to its original Sstc comparator.
    unsafe fn comparison() -> u64;

    /// # Safety
    /// The caller owns the hart's admitted Sstc comparator and wake path.
    unsafe fn set_comparison(count: u64);
}

pub struct SupervisorOperations {
    pub mask: fn(Cause) -> usize,
    pub decode: fn(usize) -> Option<Cause>,
    pub enabled: unsafe fn() -> usize,
    pub set_enabled: unsafe fn(usize, bool),
    pub pending: unsafe fn() -> usize,
    pub clear_software: unsafe fn(),
    pub comparison: unsafe fn() -> u64,
    pub set_comparison: unsafe fn(u64),
}

impl SupervisorOperations {
    pub const fn new<R: SupervisorRegisters>() -> Self {
        Self {
            mask: R::mask,
            decode: R::decode,
            enabled: R::enabled,
            set_enabled: R::set_enabled,
            pending: R::pending,
            clear_software: R::clear_software,
            comparison: R::comparison,
            set_comparison: R::set_comparison,
        }
    }
}
