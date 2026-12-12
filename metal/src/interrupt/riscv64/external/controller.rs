//! Access to a retained controller, its route and the original User claim.
use super::{super::internal::supervisor::Reception, Barrier};
use crate::{interrupt::treaty::Receive, memory::access::treaty::register::RegisterWindow};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Scope,
    Busy,
    Capacity,
    Exhausted,
    Unconfirmed,
}

/// # Safety
/// The receiver must observe the very line used for its destructive read and
/// retain the claim until the original controller accepts completion.
pub unsafe trait UserReceiver: Receive<Error = Failure> {
    fn user_window_pending(&self) -> Result<bool, Failure>;
    fn expected<'a>(claim: &Self::Claim<'a>) -> bool
    where
        Self: 'a;
}

/// # Safety
/// Access must stay bound to the admitted physical scope and line. Report
/// any unconfirmed pause or enable without losing the original operation.
pub unsafe trait UserAccess {
    type Destination: Copy;
    type Receiver<'a>: UserReceiver
    where
        Self: 'a;
    fn pending_hint(&self, index: usize, local: &Reception) -> Result<bool, Failure>;
    fn receiver<'a>(
        &'a mut self,
        destination: Self::Destination,
        local: &'a Reception,
    ) -> Result<Self::Receiver<'a>, Failure>;
    fn pause_reception(&mut self, index: usize, local: &mut Reception) -> Result<(), Failure>;
    /// # Safety
    /// The caller has armed the original local trap entry for this input.
    unsafe fn resume_reception(
        &mut self,
        index: usize,
        local: &mut Reception,
    ) -> Result<(), Failure>;
}

/// # Safety
/// Reborrow the original controller for the supplied register mapping and
/// preserve its actual context identity across every reborrow.
pub unsafe trait UserController: 'static {
    type Destination: Copy;
    type Access<'a>: UserAccess<Destination = Self::Destination>
    where
        Self: 'a;
    fn index(destination: Self::Destination) -> usize;
    /// # Safety
    /// The original mapping and ordering guarantees remain in force.
    unsafe fn access<'a>(
        &'a mut self,
        mapping: &'a mut RegisterWindow<'_>,
        barrier: Barrier,
    ) -> Result<Self::Access<'a>, Failure>;
}
