//! One authorized Zero operation on an exact holding.

use super::{CareControl, CareOutcome, CareReceiver, CareSlice, receiver::Operation};
use crate::basis::hold::{Error, Flat, HeldAt};
use crate::{
    basis::{
        care::CareId,
        material::{CellLocator, CellPermit, Rights, grip},
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::sync::treaty::{TurnAccess, TurnMode},
};

/// Prepaid position and history for one original zero operation.
pub type CareZero = Operation<1>;

impl CareZero {
    /// Select this exact zero receiver and maintenance round for WRITE.
    pub fn access_request(&'static self, round: CareId) -> grip::Spec {
        grip::Spec::for_maintenance(round, CareReceiver::Zero(self).id(), Rights::WRITE)
    }

    pub fn observe(&self) -> Result<Option<grip::Id>, Error> {
        Ok(self.active_ids()?.map(|[access]| access))
    }

    pub fn receipt(&self, access: grip::Id) -> Result<Option<CareOutcome>, Error> {
        self.outcome([access])
    }

    pub fn acknowledge(&self, access: grip::Id) -> Result<(), Error> {
        self.forget([access])
    }

    /// Perform the original accepted write outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the original coherent-RAM qualification and exclude
    /// conflicting access until completion is published.
    pub unsafe fn clear(&'static self, access: grip::Id) -> Result<(), Error> {
        if let Some(claim) = self.claim([access])? {
            unsafe { claim.clear() };
        }
        Ok(())
    }

    fn with_maintenance_authority<R>(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        control: CareControl,
        authority: HoldingAccess<CellPermit>,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellLocator) -> Result<R, Error>,
    ) -> Result<R, Error> {
        flat.with_slot_plan::<{ 3 + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
            expected,
            mode,
            |plan| {
                control.plan(plan)?;
                authority
                    .plan(plan)
                    .map_err(crate::basis::material::Error::from)?;
                self.plan(plan);
                Ok(())
            },
            |held, cell| {
                flat.check_maintenance_access_locked(held, expected, control)?;
                apply(held, cell)
            },
        )
    }

    /// Prepare one bounded zero operation under the real current physical
    /// byte grant. It consumes the old stable boundary and reserves the
    /// original exception slot, without exposing any storage.
    pub fn prepare(
        &'static self,
        flat: &Flat,
        slice: CareSlice<impl Into<CareControl>>,
        mode: TurnMode,
    ) -> Result<grip::Id, Error> {
        let after = slice.after;
        let (side, control) = slice.observe_control();
        self.with_maintenance_authority(
            flat,
            side.slot,
            control,
            side.physical.authority,
            mode,
            |held, cell| {
                let [access] = self.prepare_held(held, [flat], &[side], [after], [cell])?;
                Ok(access)
            },
        )
    }

    /// Accept the exact prepared zero only while the original physical
    /// byte grant is still live. The receiver retains the actual mapping.
    pub fn accept(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        access: grip::Id,
        control: impl Into<CareControl>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let control = control.into();
        let [original] = self.original_sides([access], &[control])?;
        if original.slot != expected || original.physical.round != id {
            return Err(Error::Scope);
        }
        self.with_maintenance_authority(
            flat,
            expected,
            control,
            original.physical.authority,
            mode,
            |held, cell| self.accept_held(held, [cell], [access]),
        )
    }

    pub fn cancel(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(flat, expected, id, access, CareOutcome::Cancelled, mode)
    }

    /// Finish the original completed operation even when its grant or
    /// Flat ordinary admission has closed. The next synchronization
    /// must match this exact grip::Id.
    pub fn finish(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(flat, expected, id, access, CareOutcome::Completed, mode)
    }

    fn settle_zero(
        &'static self,
        flat: &Flat,
        expected: HeldAt,
        id: CareId,
        access: grip::Id,
        outcome: CareOutcome,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if expected.flat() != flat.id() {
            return Err(Error::Scope);
        }
        self.settle::<5>([access], outcome, mode, |[side]| {
            side.slot == expected && side.physical.0 == id
        })
    }
}
