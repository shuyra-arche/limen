//! Native supervisor comparison and retained User-window contracts.

/// Direct access to one executing hart's optional Sstc comparator.
/// This is independent of supervisor interrupt reception and SBI TIME.
///
/// # Safety
/// Reads and writes refer to the current hart's actual stimecmp register,
/// in the same count domain as its admitted time counter. Preserve native
/// register ordering. Implementing this contract does not establish that
/// Sstc exists or that supervisor access has been granted.
pub unsafe trait SstcRegisters {
    /// # Safety
    /// The current hart grants access to its original Sstc comparator.
    unsafe fn comparison() -> u64;

    /// # Safety
    /// The caller owns this hart's admitted comparator and retains its
    /// original stop and wake obligations until readback and settlement.
    unsafe fn set_comparison(count: u64);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Scope,
    Context,
    Busy,
    Range,
    Firmware(isize),
    Unconfirmed,
}
/// The installed owner retains the original time domain and interrupt line.
/// # Safety
/// The reported source clock must remain the original for the full lifetime.
/// Only a confirmed idle comparator may be returned for reappointment.
pub unsafe trait UserTimer<'source>:
    crate::interrupt::treaty::StopTimer<Failure = Failure>
{
    fn source_clock(&self) -> &'source crate::chrono::treaty::Clock;
    fn idle(&self) -> bool;
    fn pending(&self) -> Result<bool, Failure>;
}
