//! Contract for a retained supervisor comparison in a native User window.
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
