//! A native absolute comparator with its original stop reception path.

use super::{AbsoluteTimer, ReminderProgress, TimerReceipt};
use crate::{
    chrono::treaty::{Clock, Deadline},
    processor::treaty::Interrupt,
};

/// The original absolute comparison and actual native reception belong to
/// the same local source. The unsafe AbsoluteTimer contract restricts implementations
/// to real admitted native owners. A relative reminder is not a StopTimer.
///
/// This contract does not itself certify a budget, elapsed or charged stop
/// bound, or exclusive installed execution coverage.
pub trait StopTimer: AbsoluteTimer {
    fn clock(&self) -> &Clock;

    /// Revalidate the actual native comparison and its receive path before
    /// entry. This does not by itself certify the remaining time margin.
    fn coverage(&mut self) -> Result<Deadline<'_>, Self::Failure>;

    /// Receive this source's actual live expiry, stopping its delivery.
    /// An early hint may leave the original comparison live.
    ///
    /// # Safety
    /// The trusted caller retains the original receiver and stop/wake
    /// obligations, excludes nested access, and does not return an execution
    /// whose only accepted stop coverage was lost.
    unsafe fn accept_interrupt<'frame>(
        &mut self,
        interrupt: Interrupt<'frame>,
    ) -> Result<Option<TimerReceipt<'frame>>, Self::Failure>;

    /// No live absolute request remains. Settle what can be closed without
    /// losing the original native delivery. A source requiring an actual
    /// claim may retain the earlier armed comparison until reception.
    ///
    /// # Safety
    /// All business wake and stop obligations have settled or transferred.
    /// The original owner still receives and completes any owed IRQ.
    unsafe fn settle_idle(&mut self) -> Result<ReminderProgress, Self::Failure>;
}
