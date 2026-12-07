//! One authorized Zero operation and its Flat entry points.

use super::super::{ContentBoundary, Error, Flat, HeldAt};
use super::{
    CareReceiver, MaintenanceControl, MaintenanceOutcome, MaintenanceSlice, ObservedSlice,
    receiver::{Operation, Side},
};
use crate::{
    basis::{
        cell::{CareId, CellPermit, CellRef, Rights, UseId, UseRequest},
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};

/// Prepaid position and history for one original zero operation.
pub struct MaintenanceZero(pub(super) Operation<1>);

impl MaintenanceZero {
    pub const fn new() -> Self {
        Self(Operation::new())
    }

    /// Select this exact zero receiver and maintenance round for WRITE.
    pub fn access_request(&'static self, round: CareId) -> UseRequest {
        UseRequest::for_maintenance(round, CareReceiver::Zero(self).id(), Rights::WRITE)
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<UseId>, Error> {
        Ok(self.0.observe()?.map(|[access]| access))
    }

    pub fn receipt(&self, access: UseId) -> Result<Option<MaintenanceOutcome>, Error> {
        self.0.receipt([access])
    }

    pub fn acknowledge(&self, access: UseId) -> Result<(), Error> {
        self.0.acknowledge([access])
    }

    fn slice(&self, access: UseId) -> Result<ObservedSlice, Error> {
        Ok(self.0.slices([access])?[0])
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

impl Default for MaintenanceZero {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    fn with_maintenance_authority<R>(
        &self,
        expected: HeldAt,
        control: MaintenanceControl,
        authority: HoldingAccess<CellPermit>,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_holding_plan::<{ 3 + 2 * HOLDING_TURNS }, { 2 * HOLDING_PINS }, _>(
            expected,
            mode,
            |plan| {
                control.plan(plan)?;
                authority
                    .plan(plan)
                    .map_err(crate::basis::cell::Error::from)?;
                receiver.plan(plan);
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
        slice: MaintenanceSlice<impl Into<MaintenanceControl>>,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
    ) -> Result<UseId, Error> {
        let (slice, control) = slice.observe_control();
        self.with_maintenance_authority(
            slice.held,
            control,
            slice.authority,
            receiver,
            mode,
            |held, cell| {
                let boundary = ContentBoundary {
                    held: slice.held,
                    maintenance: slice.round,
                    after: slice.after,
                };
                let cancellation = self.plan_content_access_locked(held, boundary)?;
                let [access] = receiver.0.prepare(
                    held,
                    [Side::new(self, slice)],
                    [cell],
                    [Rights::WRITE],
                    CareReceiver::Zero(receiver),
                )?;
                self.publish_content_access_locked(held, boundary, cancellation);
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
        control: impl Into<MaintenanceControl>,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let control = control.into();
        let original = receiver.slice(access)?;
        if original.held != expected
            || original.round != id
            || original.control != control.reference().physical()
        {
            return Err(Error::Scope);
        }
        self.with_maintenance_authority(
            expected,
            control,
            original.authority,
            receiver,
            mode,
            |held, cell| {
                Ok(receiver
                    .0
                    .accept(held, [cell], [access], CareReceiver::Zero(receiver))?)
            },
        )
    }

    pub fn cancel_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, true, mode)
    }

    /// Finish the original completed operation even when its grant or
    /// Flat ordinary admission has closed. The next synchronization
    /// must match this exact UseId.
    pub fn finish_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, false, mode)
    }

    fn settle_zero(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        receiver: &'static MaintenanceZero,
        cancel: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        receiver.0.settle::<5>(
            [access],
            CareReceiver::Zero(receiver),
            cancel,
            mode,
            |[side]| side.held == expected && side.round == id,
        )
    }
}
