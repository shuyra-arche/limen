//! Ordinary Slot maintenance admission, control and release.
use super::{
    Boundary, CareId, CareMode, CareRequest, CareRequestId, CareResult, Error, Flat, FlatPermit,
    FlatRight, HeldAt, PAIR_MAINTENANCE_TURNS, Successor, control,
};
use crate::basis::{
    hold::slot::reference::SlotPlan,
    material::{CellReturn, grip},
    pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, HoldingIdentity, Observe},
};
use crate::utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace};

impl Flat {
    fn ordinary_controllers(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingAccess<FlatPermit, Observe>,
    ) -> Result<(HoldingIdentity, Successor), Error> {
        if expected.flat() != self.id {
            return Err(Error::Scope);
        }
        self.locked(held)?.admit_ordinary()?;
        self.check_right(held, expected, current.reference(), FlatRight::Maintain)?;
        self.check_right(held, expected, successor, FlatRight::Maintain)?;
        if current.pend_id() == successor.pend_id() {
            return Err(Error::Scope);
        }
        Ok((current.identity(), Successor::Ordinary(successor)))
    }

    pub(crate) fn offer_maintenance_held(
        &self,
        original: SlotPlan,
        held: &mut TurnAccess<'_>,
        maintenance: CareMode,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingAccess<FlatPermit, Observe>,
        request: &'static CareRequest,
    ) -> Result<CareRequestId, Error> {
        original.cell(held)?;
        let expected = original.at();
        let (current, successor) = self.ordinary_controllers(held, expected, current, successor)?;
        request.offer(held, expected, maintenance, current, successor)
    }

    pub(crate) fn begin_maintenance_held(
        &self,
        original: SlotPlan,
        held: &mut TurnAccess<'_>,
        ticket: CareRequestId,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingAccess<FlatPermit, Observe>,
    ) -> Result<CareId, Error> {
        let cell = original.cell(held)?;
        let expected = original.at();
        let (current, successor) = self.ordinary_controllers(held, expected, current, successor)?;
        self.begin_consented(held, expected, cell, ticket, current, successor)
    }
}

impl Flat {
    fn with_controllers<T>(
        &self,
        expected: HeldAt,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingAccess<FlatPermit, Observe>,
        mode: TurnMode,
        request: impl FnOnce(&mut TurnPlan<'_, '_>),
        apply: impl FnOnce(SlotPlan, &mut TurnAccess<'_>) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let original = self.prepare_slot(expected)?;
        let mut work = TurnWorkspace::<PAIR_MAINTENANCE_TURNS>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        original.plan(&mut plan);
        current.plan(&mut plan)?;
        successor.plan(&mut plan)?;
        request(&mut plan);
        plan.acquire(mode, |held| apply(original, held))?
    }

    fn ordinary_succession(
        &self,
        expected: HeldAt,
        ticket: CareRequestId,
        successor: HoldingAccess<FlatPermit>,
        round: Option<CareId>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_slot_plan::<{ 3 + HOLDING_TURNS }, HOLDING_PINS, _>(
            expected,
            mode,
            |plan| {
                successor.plan(plan)?;
                ticket.plan(plan);
                Ok(())
            },
            |held, cell| {
                let state = self.locked(held)?;
                state.check_ordinary()?;
                if round.is_none() {
                    state.check_open()?;
                }
                self.check_right(held, expected, successor.reference(), FlatRight::Maintain)?;
                self.succeed_held(held, expected, cell, round, ticket, successor.into())
            },
        )
    }
}

impl CareRequest {
    /// Prepay one exact request with a separate live successor root.
    /// The successor must accept this specific offer before freeze.
    pub fn prepare(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        maintenance: CareMode,
        current: HoldingAccess<FlatPermit>,
        successor: HoldingAccess<FlatPermit, Observe>,
        mode: TurnMode,
    ) -> Result<CareRequestId, Error> {
        flat.with_controllers(
            expected,
            current,
            successor,
            mode,
            |plan| self.plan(plan),
            |original, held| {
                flat.offer_maintenance_held(original, held, maintenance, current, successor, self)
            },
        )
    }
}

impl CareRequestId {
    pub fn accept(
        self,
        flat: &Flat,
        expected: HeldAt,
        successor: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        flat.ordinary_succession(expected, self, successor, None, mode)
    }

    /// Freeze one complete Slot only with its original accepted request
    /// and both still-live roots. The Cell retains the drain independently.
    pub fn begin(
        self,
        flat: &Flat,
        expected: HeldAt,
        current: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<CareId, Error> {
        let successor = control::maintenance_successor(self)?;
        flat.with_controllers(
            expected,
            current,
            successor,
            mode,
            |plan| self.plan(plan),
            |original, held| flat.begin_maintenance_held(original, held, self, current, successor),
        )
    }

    /// Consume the pre-accepted succession only when the original round
    /// has no work in its exclusive access phase.
    pub fn takeover(
        self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        successor: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        flat.ordinary_succession(expected, self, successor, Some(id), mode)
    }

    /// Reopen only the original synchronized round on the exact live
    /// Slot in an Open Flat. Existing grants are not reissued.
    pub fn open(
        self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        after: Option<grip::Id>,
        current: HoldingAccess<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        flat.with_slot_plan::<{ 3 + HOLDING_TURNS }, HOLDING_PINS, _>(
            expected,
            mode,
            |plan| {
                self.plan(plan);
                current.plan(plan)?;
                Ok(())
            },
            |held, cell| {
                flat.locked(held)?.admit_ordinary()?;
                let exit = flat.check_controlled_exit(
                    held,
                    cell,
                    Boundary {
                        held: expected,
                        maintenance: id,
                        after,
                    },
                    self,
                    current.into(),
                    CareResult::Opened,
                )?;
                Flat::commit_cell_exit(held, cell, &exit)?;
                flat.finish_open(held, exit);
                Ok(())
            },
        )
    }

    /// Release this exact synchronized round to the original prepaid
    /// return owner. An already Shutting Flat can use this exit without
    /// reopening ordinary admission.
    pub fn release(
        self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        after: Option<grip::Id>,
        current: HoldingAccess<FlatPermit>,
        release: HoldingAccess<FlatPermit>,
        receiver: &'static CellReturn,
        mode: TurnMode,
    ) -> Result<(), Error> {
        flat.with_slot_plan::<{ 4 + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
            expected,
            mode,
            |plan| {
                self.plan(plan);
                current.plan(plan)?;
                release.plan(plan)?;
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| {
                flat.locked(held)?.check_ordinary()?;
                flat.check_right(held, expected, release.reference(), FlatRight::Release)?;
                let prepaid = flat.locked(held)?.original(expected)?.cell.prepaid_return();
                receiver.check_disposition(held, cell.id(), prepaid)?;
                let exit = flat.check_controlled_exit(
                    held,
                    cell,
                    Boundary {
                        held: expected,
                        maintenance: id,
                        after,
                    },
                    self,
                    current.into(),
                    CareResult::Released,
                )?;
                Flat::commit_cell_exit(held, cell, &exit)?;
                let disposition = flat.consume_maintained(held, exit, None);
                receiver.receive_disposition(held, disposition);
                Ok(())
            },
        )
    }
}
