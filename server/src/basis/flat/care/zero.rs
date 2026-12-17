//! One authorized Zero operation and its Flat entry points.

use super::super::{Error, Flat, HeldAt};
use super::{CareControl, CareOutcome, CareReceiver, CareSlice, receiver::Operation};
use crate::{
    basis::{
        cell::{CareId, CellLocator, CellPermit, Rights, UseId, UseRequest},
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::sync::treaty::{TurnAccess, TurnMode},
};

/// Prepaid position and history for one original zero operation.
pub struct CareZero(pub(super) Operation<1>);

impl CareZero {
    pub const fn new() -> Self {
        Self(Operation::new())
    }

    /// Select this exact zero receiver and maintenance round for WRITE.
    pub fn access_request(&'static self, round: CareId) -> UseRequest {
        UseRequest::for_maintenance(round, CareReceiver::Zero(self).id(), Rights::WRITE)
    }

    pub fn observe(&self) -> Result<Option<UseId>, Error> {
        Ok(self.0.observe()?.map(|[access]| access))
    }

    pub fn receipt(&self, access: UseId) -> Result<Option<CareOutcome>, Error> {
        self.0.receipt([access])
    }

    pub fn acknowledge(&self, access: UseId) -> Result<(), Error> {
        self.0.acknowledge([access])
    }

    /// Perform the original accepted write outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the original coherent-RAM qualification and exclude
    /// conflicting access until completion is published.
    pub unsafe fn clear(&'static self, access: UseId) -> Result<(), Error> {
        if let Some(claim) = self.0.claim([access])? {
            unsafe { claim.clear() };
        }
        Ok(())
    }
}

impl Default for CareZero {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    fn with_maintenance_authority<R>(
        &self,
        expected: HeldAt,
        control: CareControl,
        authority: HoldingAccess<CellPermit>,
        receiver: &'static CareZero,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellLocator) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_slot_plan::<{ 3 + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
            expected,
            mode,
            |plan| {
                control.plan(plan)?;
                authority
                    .plan(plan)
                    .map_err(crate::basis::cell::Error::from)?;
                receiver.0.plan(plan);
                Ok(())
            },
            |held, cell| {
                self.check_maintenance_access_locked(held, expected, control)?;
                apply(held, cell)
            },
        )
    }

    /// Prepare one bounded zero operation under the real current physical
    /// byte grant. It consumes the old stable boundary and reserves the
    /// original exception slot, without exposing any storage.
    pub fn prepare_zero(
        &self,
        slice: CareSlice<impl Into<CareControl>>,
        receiver: &'static CareZero,
        mode: TurnMode,
    ) -> Result<UseId, Error> {
        let (side, control) = slice.observe_control(self);
        self.with_maintenance_authority(
            side.slot.at,
            control,
            side.physical.authority,
            receiver,
            mode,
            |held, cell| {
                let [access] = receiver.0.prepare(
                    held,
                    [self],
                    &[side],
                    [cell],
                    [Rights::WRITE],
                    CareReceiver::Zero(receiver),
                )?;
                Ok(access)
            },
        )
    }

    /// Accept the exact prepared zero only while the original physical
    /// byte grant is still live. The receiver retains the actual mapping.
    pub fn accept_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        control: impl Into<CareControl>,
        receiver: &'static CareZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let control = control.into();
        let [original] = receiver.0.original_sides([access], &[control])?;
        if original.slot.at != expected || original.physical.round != id {
            return Err(Error::Scope);
        }
        self.with_maintenance_authority(
            expected,
            control,
            original.physical.authority,
            receiver,
            mode,
            |held, cell| {
                receiver
                    .0
                    .accept(held, [cell], [access], CareReceiver::Zero(receiver))
            },
        )
    }

    pub fn cancel_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        receiver: &'static CareZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, CareOutcome::Cancelled, mode)
    }

    /// Finish the original completed operation even when its grant or
    /// Flat ordinary admission has closed. The next synchronization
    /// must match this exact UseId.
    pub fn finish_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        receiver: &'static CareZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, CareOutcome::Completed, mode)
    }

    fn settle_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        receiver: &'static CareZero,
        outcome: CareOutcome,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if expected.flat() != self.id {
            return Err(Error::Scope);
        }
        receiver.0.settle::<5>(
            [access],
            CareReceiver::Zero(receiver),
            outcome,
            mode,
            |[side]| side.held == expected && side.round == id,
        )
    }
}
