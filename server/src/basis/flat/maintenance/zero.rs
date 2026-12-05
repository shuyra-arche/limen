//! One authorized Zero operation and its Flat entry points.

use super::super::{ContentBoundary, Error, Flat, HeldAt};
use super::{
    MaintenanceControl, MaintenanceOutcome, MaintenanceReceiver, MaintenanceSlice, ObservedSlice,
    receiver::{Operation, Side},
};
use crate::{
    basis::{
        cell::{AccessId, AccessRequest, CellPermit, CellRef, MaintenanceId, Rights},
        pend::{HOLDING_TURNS, HoldingAccess},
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
    pub fn access_request(&'static self, round: MaintenanceId) -> AccessRequest {
        AccessRequest::for_maintenance(round, MaintenanceReceiver::Zero(self).id(), Rights::WRITE)
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<AccessId>, Error> {
        Ok(self.0.observe()?.map(|[access]| access))
    }

    pub fn receipt(&self, access: AccessId) -> Result<Option<MaintenanceOutcome>, Error> {
        self.0.receipt([access])
    }

    pub fn acknowledge(&self, access: AccessId) -> Result<(), Error> {
        self.0.acknowledge([access])
    }

    fn slice(&self, access: AccessId) -> Result<ObservedSlice, Error> {
        Ok(self.0.slices([access])?[0])
    }

    fn replay(
        &self,
        at: HeldAt,
        round: MaintenanceId,
        access: AccessId,
        cancel: bool,
    ) -> Result<bool, Error> {
        self.0.replay([access], cancel, |[side]| {
            side.held == at && side.round == round
        })
    }

    /// Perform the original accepted write outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the original coherent-RAM qualification and exclude
    /// conflicting access until completion is published.
    pub unsafe fn clear(&'static self, access: AccessId) -> Result<(), Error> {
        if let Some([bytes]) = self.0.claim([access])? {
            unsafe { bytes.clear() };
            self.0.complete();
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
        self.with_holding_plan::<{ 3 + 2 * HOLDING_TURNS }, _>(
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
    ) -> Result<AccessId, Error> {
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
                    MaintenanceReceiver::Zero(receiver),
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
        id: MaintenanceId,
        access: AccessId,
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
                Ok(receiver.0.accept(
                    held,
                    [cell],
                    [access],
                    MaintenanceReceiver::Zero(receiver),
                )?)
            },
        )
    }

    pub fn cancel_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, true, mode)
    }

    /// Finish the original completed operation even when its grant or
    /// Flat ordinary admission has closed. The next synchronization
    /// must match this exact AccessId.
    pub fn finish_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceZero,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, false, mode)
    }

    fn settle_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceZero,
        cancel: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        if receiver.replay(expected, id, access, cancel)? {
            return Ok(());
        }
        let attempt = (|| {
            let original = receiver.slice(access)?;
            if original.held != expected || original.round != id {
                return Err(Error::Scope);
            }
            let registrations = receiver.0.registrations([access])?;
            self.with_holding_plan::<4, _>(
                expected,
                mode,
                |plan| {
                    receiver.plan(plan);
                    if let Some(original) = registrations[0] {
                        original.plan_branch(plan);
                    }
                    Ok(())
                },
                |held, cell| {
                    Ok(receiver.0.settle(
                        held,
                        [cell],
                        [access],
                        MaintenanceReceiver::Zero(receiver),
                        cancel,
                        registrations,
                    )?)
                },
            )
        })();
        if attempt.is_err() && receiver.replay(expected, id, access, cancel)? {
            return Ok(());
        }
        attempt
    }
}
