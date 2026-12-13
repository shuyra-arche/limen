//! RISC-V supervisor interrupt reception register operations.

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
}

pub struct SupervisorOperations {
    pub mask: fn(Cause) -> usize,
    pub decode: fn(usize) -> Option<Cause>,
    pub enabled: unsafe fn() -> usize,
    pub set_enabled: unsafe fn(usize, bool),
    pub pending: unsafe fn() -> usize,
    pub clear_software: unsafe fn(),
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
        }
    }
}
