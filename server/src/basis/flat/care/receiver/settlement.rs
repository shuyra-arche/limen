//! Exact cancel, completion and recovery of the original receiver positions.
use super::{
    Access, COMPLETED, CareOutcome, CareReceiver, History, Operation, Position, Receipt,
    Settlement, Use,
};
use crate::basis::{
    cell::{CellLocator, UseId, care::usage},
    flat::Error,
};
use crate::utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace};
use core::{mem, sync::atomic::Ordering::Acquire};

impl<const N: usize> Operation<N>
where
    CareReceiver: From<&'static Self>,
{
    /// Settle an explicit cancel or finish using only the original
    /// receiver boundaries. Admission authority is not required to end
    /// an effect, and replay still names the exact original operation.
    pub(in crate::basis::flat::care) fn settle<const TURNS: usize>(
        &'static self,
        uses: [UseId; N],
        outcome: CareOutcome,
        mode: TurnMode,
        matches: impl Fn([History; N]) -> bool,
    ) -> Result<(), Error> {
        let original = self.position.acquire(|position| {
            if Receipt::replay(position, uses, outcome, &matches)? {
                return Ok(None);
            }
            let original = position.pending().ok_or(Error::Gone)?.settlement();
            if original.ids() != uses || !matches(original.sides) {
                return Err(Error::Scope);
            }
            Ok(Some(original))
        })??;
        let Some(original) = original else {
            return Ok(());
        };
        let attempt = self.settle_observed::<TURNS>(&original, outcome, mode);
        // The observed participants may already have retired.
        if attempt.is_err()
            && self
                .position
                .acquire(|position| Receipt::replay(position, uses, outcome, matches))??
        {
            return Ok(());
        }
        attempt
    }

    // Collect only the receiver, exact original Slot/Cell pairs and
    // retained physical branches. No admission chain or copied byte grant
    // enters this settlement frame.
    #[inline(never)]
    fn settle_observed<const TURNS: usize>(
        &'static self,
        original: &Settlement<N>,
        outcome: CareOutcome,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut candidates = [None; N];
        for (candidate, side) in candidates.iter_mut().zip(original.sides) {
            *candidate = Some(side.slot.discover()?);
        }
        let candidates = candidates.map(|candidate| candidate.expect("one original plan per side"));
        let mut work = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { None }; N];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        for registration in original.state.into_iter().flatten() {
            registration.plan_retirement(&mut plan)?;
        }
        for candidate in candidates {
            candidate.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let cells = candidates.map(|candidate| candidate.reference());
            self.settle_locked(held, cells, original, outcome)
        })?
    }

    fn settle_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        original: &Settlement<N>,
        outcome: CareOutcome,
    ) -> Result<(), Error> {
        let position = self.position(held);
        if let Some(receipt) = Receipt::read(position, original.ids()) {
            return if receipt.state == outcome {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let access = position.pending().ok_or(Error::Gone)?;
        let current = access.settlement();
        if current.sides != original.sides {
            return Err(Error::Scope);
        }
        if current.state != original.state {
            return Err(TurnAcquireError::Busy.into());
        }
        match (&access.state, outcome) {
            (Use::Pending(_), CareOutcome::Cancelled) => {}
            (Use::Ready(_), CareOutcome::Completed) if self.effect.load(Acquire) == COMPLETED => {}
            _ => return Err(Error::Conflict),
        }
        let receiver = CareReceiver::from(self);
        for (side, cell) in current.sides.into_iter().zip(cells) {
            side.slot.check_receiver(held, cell, Some(receiver))?;
        }
        match outcome {
            CareOutcome::Cancelled => self.cancel_prepared(held, cells)?,
            // The matching resident effect published actual completion.
            CareOutcome::Completed => unsafe { self.finish_accepted(held, cells) }?,
        }
        for side in current.sides {
            side.slot.detach_receiver(held, receiver);
        }
        *self.position(held) = Position::Ready(Receipt {
            sides: current.sides,
            state: outcome,
        });
        Ok(())
    }

    // Keep the mutually exclusive material moves and their large failure
    // returns in separate frames. The AArch64 Debug cancellation chain
    // exceeded its resident dispatcher stack when both were in settle.
    #[inline(never)]
    fn cancel_prepared(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
    ) -> Result<(), Error> {
        let Position::Pending(Access {
            sides,
            state: Use::Pending(uses),
        }) = mem::replace(self.position(held), Position::Vacant)
        else {
            unreachable!("preflighted prepared receiver");
        };
        if let Err((error, uses)) =
            usage::cancel_all(held, cells, CareReceiver::from(self).id(), uses)
        {
            *self.position(held) = Position::Pending(Access {
                sides,
                state: Use::Pending(uses),
            });
            return Err(error.into());
        }
        Ok(())
    }

    /// # Safety
    /// The exact accepted effect published completion in the same Turn.
    /// Every Slot remains protected until its receiver edge is detached.
    #[inline(never)]
    unsafe fn finish_accepted(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
    ) -> Result<(), Error> {
        let Position::Pending(Access {
            sides,
            state: Use::Ready(uses),
        }) = mem::replace(self.position(held), Position::Vacant)
        else {
            unreachable!("preflighted accepted receiver");
        };
        // Cell checks every side before returning any physical mapping.
        if let Err((error, uses)) =
            unsafe { usage::finish_all(held, cells, CareReceiver::from(self).id(), uses) }
        {
            *self.position(held) = Position::Pending(Access {
                sides,
                state: Use::Ready(uses),
            });
            return Err(error.into());
        }
        Ok(())
    }

    pub(in crate::basis::flat::care) fn recover<const TURNS: usize>(
        &'static self,
        access: UseId,
        mode: TurnMode,
    ) -> Result<CareOutcome, Error> {
        let original = self.position.acquire(|position| {
            if let Position::Ready(receipt) = position {
                return if receipt.sides.iter().any(|side| side.access() == access) {
                    Ok(Err(receipt.state))
                } else {
                    Err(Error::Scope)
                };
            }
            let original = position.pending().ok_or(Error::Gone)?.settlement();
            if !original.ids().contains(&access) {
                return Err(Error::Scope);
            }
            if original.state.is_some() && self.effect.load(Acquire) != COMPLETED {
                return Err(TurnAcquireError::Busy.into());
            }
            Ok(Ok(original))
        })??;
        let original = match original {
            Ok(original) => original,
            Err(outcome) => return Ok(outcome),
        };
        let outcome = match original.state {
            None => CareOutcome::Cancelled,
            Some(_) => CareOutcome::Completed,
        };
        match self.settle_observed::<TURNS>(&original, outcome, mode) {
            Ok(()) => Ok(outcome),
            // Another recovery may have retired the original Slots
            // between observation and collection of the original Cells.
            Err(error) => self.outcome(original.ids()).ok().flatten().ok_or(error),
        }
    }
}
