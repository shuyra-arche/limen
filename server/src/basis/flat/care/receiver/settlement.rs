//! Exact cancel, completion and recovery of the original receiver positions.
use super::{
    COMPLETED, CareOutcome, CareReceiver, Exit, History, Operation, Position, Receipt, Settlement,
    Work,
};
use crate::basis::{
    cell::{CellLocator, UseId, care::usage},
    flat::Error,
};
use crate::utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace};
use core::{mem, sync::atomic::Ordering::Acquire};

impl<const N: usize> Operation<N> {
    /// Settle an explicit cancel or finish using only the original
    /// receiver boundaries. Admission authority is not required to end
    /// an effect, and replay still names the exact original operation.
    pub(in crate::basis::flat::care) fn settle<const TURNS: usize>(
        &self,
        accesses: [UseId; N],
        receiver: CareReceiver,
        exit: Exit,
        mode: TurnMode,
        matches: impl Fn([History; N]) -> bool,
    ) -> Result<(), Error> {
        if self.replay(accesses, exit, &matches)? {
            return Ok(());
        }
        let attempt = (|| {
            let original = self.position.acquire(|position| {
                let original = position.settlement().ok_or(Error::Gone)?;
                if original.ids() != accesses || !matches(original.history()) {
                    return Err(Error::Scope);
                }
                Ok(original)
            })??;
            self.settle_observed::<TURNS>(&original, receiver, exit, mode)
        })();
        if attempt.is_err() && self.replay(accesses, exit, matches)? {
            return Ok(());
        }
        attempt
    }

    // Collect only the receiver, exact original Holding/Cell pairs and
    // retained physical branches. No admission chain or copied byte grant
    // enters this settlement frame.
    #[inline(never)]
    fn settle_observed<const TURNS: usize>(
        &self,
        original: &Settlement<N>,
        receiver: CareReceiver,
        exit: Exit,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut candidates = [None; N];
        for (candidate, side) in candidates.iter_mut().zip(original.sides) {
            *candidate = Some(side.holding.discover()?);
        }
        let candidates = candidates.map(|candidate| candidate.expect("one original plan per side"));
        let mut work = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { None }; N];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        for registration in original.registrations.into_iter().flatten() {
            registration.plan_retirement(&mut plan)?;
        }
        for candidate in candidates {
            candidate.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let cells = candidates.map(|candidate| candidate.reference());
            self.settle_locked(held, cells, original, receiver, exit)
        })?
    }

    fn settle_locked(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        original: &Settlement<N>,
        receiver: CareReceiver,
        exit: Exit,
    ) -> Result<(), Error> {
        let position = self.position(held);
        let outcome = exit.outcome();
        if let Some(receipt) = position.receipt(original.ids()) {
            return if receipt.outcome == outcome {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let current = position.settlement().ok_or(Error::Gone)?;
        if current.history() != original.history() {
            return Err(Error::Scope);
        }
        if current.registrations != original.registrations {
            return Err(TurnAcquireError::Busy.into());
        }
        match (position, exit) {
            (Position::Prepared(_), Exit::Abort) => {}
            (Position::Accepted(_), Exit::Finish) if self.effect.load(Acquire) == COMPLETED => {}
            _ => return Err(Error::Conflict),
        }
        for (side, cell) in current.sides.into_iter().zip(cells) {
            side.holding.check_receiver(held, cell, Some(receiver))?;
        }
        match exit {
            Exit::Abort => self.cancel_prepared(held, cells)?,
            // The matching resident effect published actual completion.
            Exit::Finish => unsafe { self.finish_accepted(held, cells) }?,
        }
        for side in current.sides {
            side.holding.detach_receiver(held, receiver);
        }
        *self.position(held) = Position::Settled(Receipt {
            sides: current.history(),
            outcome,
        });
        Ok(())
    }

    // Keep the mutually exclusive material moves and their large failure
    // returns in separate frames. The AArch64 Debug cancellation chain
    // exceeded its resident dispatcher stack when both were in settle.
    #[inline(never)]
    fn cancel_prepared(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
    ) -> Result<(), Error> {
        let Position::Prepared(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted prepared receiver");
        };
        if let Err((error, accesses)) = usage::cancel_all(held, cells, work.accesses) {
            *self.position(held) = Position::Prepared(Work {
                holdings: work.holdings,
                accesses,
            });
            return Err(error.into());
        }
        Ok(())
    }

    /// # Safety
    /// The exact accepted effect published completion in the same Turn.
    /// Every Holding remains protected until its receiver edge is detached.
    #[inline(never)]
    unsafe fn finish_accepted(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
    ) -> Result<(), Error> {
        let Position::Accepted(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted accepted receiver");
        };
        // Cell checks every side before returning any physical mapping.
        if let Err((error, accesses)) = unsafe { usage::finish_all(held, cells, work.accesses) } {
            *self.position(held) = Position::Accepted(Work {
                holdings: work.holdings,
                accesses,
            });
            return Err(error.into());
        }
        Ok(())
    }

    pub(in crate::basis::flat::care) fn recover<const TURNS: usize>(
        &self,
        access: UseId,
        receiver: CareReceiver,
        mode: TurnMode,
    ) -> Result<CareOutcome, Error> {
        let original = self.position.acquire(|position| {
            if let Position::Settled(receipt) = position {
                return if receipt.sides.iter().any(|side| side.access == access) {
                    Ok(Err(receipt.outcome))
                } else {
                    Err(Error::Scope)
                };
            }
            let original = position.settlement().ok_or(Error::Gone)?;
            if !original.ids().contains(&access) {
                return Err(Error::Scope);
            }
            if original.registrations.is_some() && self.effect.load(Acquire) != COMPLETED {
                return Err(TurnAcquireError::Busy.into());
            }
            Ok(Ok(original))
        })??;
        let original = match original {
            Ok(original) => original,
            Err(outcome) => return Ok(outcome),
        };
        let exit = match original.registrations {
            None => Exit::Abort,
            Some(_) => Exit::Finish,
        };
        match self.settle_observed::<TURNS>(&original, receiver, exit, mode) {
            Ok(()) => Ok(exit.outcome()),
            // Another recovery may have retired the original Holdings
            // between observation and collection of the original Cells.
            Err(error) => self.receipt(original.ids()).ok().flatten().ok_or(error),
        }
    }
}
