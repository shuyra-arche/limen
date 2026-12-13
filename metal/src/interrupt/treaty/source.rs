//! Bind one actual StopTimer for resident consumers without propagating
//! its concrete type or discarding its original native failures.

use core::{any::TypeId, fmt, mem::MaybeUninit};

use super::{AbsoluteTimer, ReminderProgress, StopTimer, TimerEffect, TimerReceipt};
use crate::{
    chrono::treaty::{Clock, Deadline},
    interrupt::treaty::reception::timer::Failure,
    processor::treaty::Interrupt,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApicFailure {
    Scope,
    Busy,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GicFailure {
    Scope,
    Busy,
    Exhausted,
    Special(u32),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComparatorFailure {
    Scope,
    Busy,
    Range,
    Unconfirmed,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReceptionFailure {
    Comparator(ComparatorFailure),
    Receiver(GicFailure),
    Empty,
}
/// One original native diagnostic crossing the resident StopTimer boundary.
///
/// The value retains its concrete type and equality. It is not completion
/// evidence: the original timer still owns every pending effect and lease.
/// Copying a failure copies only its diagnostic, never the timer's authority.
///
/// The inline budget is 24 bytes with alignment at most 8. The existing
/// architecture errors and a provider error carrying a channel and generation
/// fit this budget. A larger diagnostic must stay with its typed owner and
/// supply an independently meaningful bounded diagnostic for this boundary.
#[derive(Clone, Copy)]
pub struct StopFailure {
    value: FailureValue,
    operations: &'static FailureOperations,
}

#[derive(Clone, Copy)]
// Keep the payload at offset zero with the alignment used by new's bounds.
#[repr(C, align(8))]
struct FailureValue([MaybeUninit<u64>; 3]);

struct FailureOperations {
    identity: fn() -> TypeId,
    equal: fn(&FailureValue, &FailureValue) -> bool,
    debug: fn(&FailureValue, &mut fmt::Formatter<'_>) -> fmt::Result,
}

impl FailureValue {
    /// # Safety
    /// F is the original Copy type stored by StopFailure::new. The storage
    /// retained its original alignment and was not replaced independently.
    unsafe fn read<F: Copy>(&self) -> F {
        unsafe { self.0.as_ptr().cast::<F>().read() }
    }
}

impl StopFailure {
    /// Preserve a provider's original typed diagnostic without allocation.
    /// Oversized or over-aligned values are rejected at monomorphization;
    /// the diagnostic is never truncated or cast into another failure family.
    pub fn new<F: Copy + Eq + fmt::Debug + Send + Sync + 'static>(failure: F) -> Self {
        const {
            assert!(size_of::<F>() <= size_of::<FailureValue>());
            assert!(align_of::<F>() <= align_of::<FailureValue>());
        }
        let mut value = FailureValue([MaybeUninit::uninit(); 3]);
        // Only F's initialized bytes are written. MaybeUninit preserves its
        // padding and unused inline space when the whole container is copied.
        unsafe { value.0.as_mut_ptr().cast::<F>().write(failure) };
        Self {
            value,
            operations: &FailureOperations {
                identity: TypeId::of::<F>,
                equal: |left, right| unsafe { left.read::<F>() == right.read::<F>() },
                debug: |value, formatter| {
                    formatter
                        .debug_tuple(core::any::type_name::<F>())
                        .field(&unsafe { value.read::<F>() })
                        .finish()
                },
            },
        }
    }

    /// Recover the original diagnostic only when its concrete type matches.
    /// An equally sized error from another provider does not match.
    pub fn native<F: Copy + 'static>(&self) -> Option<F> {
        ((self.operations.identity)() == TypeId::of::<F>())
            .then(|| unsafe { self.value.read::<F>() })
    }
}

impl fmt::Debug for StopFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        (self.operations.debug)(&self.value, formatter)
    }
}

impl PartialEq for StopFailure {
    fn eq(&self, other: &Self) -> bool {
        (self.operations.identity)() == (other.operations.identity)()
            && (self.operations.equal)(&self.value, &other.value)
    }
}

impl Eq for StopFailure {}

impl From<Failure> for StopFailure {
    fn from(error: Failure) -> Self {
        Self::new(error)
    }
}

impl From<ReceptionFailure> for StopFailure {
    fn from(error: ReceptionFailure) -> Self {
        Self::new(error)
    }
}

impl From<ApicFailure> for StopFailure {
    fn from(error: ApicFailure) -> Self {
        Self::new(error)
    }
}

/// The original exclusive native owner in caller-supplied resident storage.
/// Construction requires the original owner implementing the StopTimer contract.
/// The common consumer borrows this owner; no allocation, copied control
/// authority, synthetic backend or global registry is required.
#[must_use]
pub struct StopSource<T: StopTimer> {
    timer: T,
}

impl<T: StopTimer> StopSource<T> {
    pub fn new(timer: T) -> Self {
        Self { timer }
    }

    /// Move the same native owner back to the caller, with every pending
    /// effect and lease intact. This neither stops nor settles the timer.
    /// Its original recovery and retirement obligations continue with T.
    pub fn into_inner(self) -> T {
        self.timer
    }
}

unsafe impl<T: StopTimer> AbsoluteTimer for StopSource<T>
where
    T::Failure: Into<StopFailure>,
{
    type Failure = StopFailure;

    fn arm_at(&mut self, target: Deadline<'_>) -> Result<(), StopFailure> {
        self.timer.arm_at(target).map_err(Into::into)
    }

    fn advance_deadline(&mut self, target: Deadline<'_>) -> Result<(), StopFailure> {
        self.timer.advance_deadline(target).map_err(Into::into)
    }

    fn confirmed_deadline(&self) -> Result<Option<Deadline<'_>>, StopFailure> {
        self.timer.confirmed_deadline().map_err(Into::into)
    }

    fn due(&self) -> Result<bool, StopFailure> {
        self.timer.due().map_err(Into::into)
    }

    fn pending_effect(&self) -> Result<Option<TimerEffect>, StopFailure> {
        self.timer.pending_effect().map_err(Into::into)
    }

    fn confirm_effect(&mut self) -> Result<(), StopFailure> {
        self.timer.confirm_effect().map_err(Into::into)
    }

    unsafe fn clear(&mut self) -> Result<(), StopFailure> {
        unsafe { self.timer.clear() }.map_err(Into::into)
    }

    unsafe fn stop_due(&mut self) -> Result<(), StopFailure> {
        unsafe { self.timer.stop_due() }.map_err(Into::into)
    }
}

impl<T: StopTimer> StopTimer for StopSource<T>
where
    T::Failure: Into<StopFailure>,
{
    fn clock(&self) -> &Clock {
        self.timer.clock()
    }

    fn coverage(&mut self) -> Result<Deadline<'_>, StopFailure> {
        self.timer.coverage().map_err(Into::into)
    }

    unsafe fn accept_interrupt<'frame>(
        &mut self,
        interrupt: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, StopFailure> {
        unsafe { self.timer.accept_interrupt(interrupt) }.map_err(Into::into)
    }

    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, StopFailure> {
        unsafe { self.timer.settle_idle() }.map_err(Into::into)
    }
}
