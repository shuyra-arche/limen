//! Two independently authorized and physically disjoint maintenance sides.

use super::super::{ContentBoundary, Error, Flat, FlatId};
use super::{
    MaintenanceControl, MaintenanceOutcome, MaintenanceReceiver, MaintenanceSlice, ObservedSlice,
    receiver::{Operation, Side},
};
use crate::{
    basis::{
        cell::{AccessId, AccessRequest, CellRef, MaintenanceId, Rights},
        pend::{HOLDING_TURNS, Registration},
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

#[cfg(test)]
#[path = "../../../../tests/basis/flat/maintenance_copy.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::while_copy_executing;

/// A permanent ordered [source, destination] receiver and its exact history.
pub struct MaintenanceCopy(pub(super) Operation<2>);

impl MaintenanceCopy {
    pub const fn new() -> Self {
        Self(Operation::new())
    }

    /// Select this exact receiver and maintenance round as the byte audience.
    pub fn access_request(&'static self, round: MaintenanceId, rights: Rights) -> AccessRequest {
        AccessRequest::for_maintenance(round, MaintenanceReceiver::Copy(self).id(), rights)
    }

    fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<[AccessId; 2]>, Error> {
        self.0.observe()
    }

    pub fn original_pair(&self, side: AccessId) -> Result<[AccessId; 2], Error> {
        self.0.original_operation(side)
    }

    pub fn receipt(&self, accesses: [AccessId; 2]) -> Result<Option<MaintenanceOutcome>, Error> {
        self.0.receipt(accesses)
    }

    pub fn acknowledge(&self, accesses: [AccessId; 2]) -> Result<(), Error> {
        self.0.acknowledge(accesses)
    }

    fn slices(&self, accesses: [AccessId; 2]) -> Result<[ObservedSlice; 2], Error> {
        self.0.slices(accesses)
    }

    fn replay(
        &self,
        flats: [FlatId; 2],
        accesses: [AccessId; 2],
        cancel: bool,
    ) -> Result<bool, Error> {
        self.0.replay(accesses, cancel, |sides| {
            flats == sides.map(|side| side.held.flat)
        })
    }

    /// Copy the exact accepted spans outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the admitted coherent-RAM mappings and exclude all
    /// conflicting access to either non-aliasing extent.
    pub unsafe fn copy(&'static self, accesses: [AccessId; 2]) -> Result<(), Error> {
        if let Some([source, destination]) = self.0.claim(accesses)? {
            unsafe { source.copy_to(destination) };
            self.0.complete();
        }
        Ok(())
    }
}

impl Default for MaintenanceCopy {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    /// Protect the two real Flat/Holding and Cell positions, and, when
    /// admitting a new effect, both independently held physical grants.
    /// A same-Flat operation uses the same actual Turn only once.
    fn with_copy<const TURNS: usize, R>(
        &self,
        destination: &Self,
        slices: [ObservedSlice; 2],
        receiver: &'static MaintenanceCopy,
        controls: Option<[MaintenanceControl; 2]>,
        registrations: [Option<Registration>; 2],
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, [CellRef; 2]) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let [read, write] = slices;
        let source = self.prepare_holding(read.held)?;
        let target = destination.prepare_holding(write.held)?;
        let first = source.reference();
        let second = target.reference();
        if first.id() == second.id() || first.physical().overlaps(second.physical()) {
            return Err(Error::Scope);
        }
        // The caller budgets either four full admission paths or the two
        // retained physical branches needed for independent settlement.
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut plan = workspace.plan();
        source.plan(&mut plan);
        target.plan(&mut plan);
        receiver.plan(&mut plan);
        if let Some([read_control, write_control]) = controls {
            read.authority
                .plan(&mut plan)
                .map_err(crate::basis::cell::Error::from)?;
            write
                .authority
                .plan(&mut plan)
                .map_err(crate::basis::cell::Error::from)?;
            read_control.plan(&mut plan)?;
            write_control.plan(&mut plan)?;
        }
        for original in registrations.into_iter().flatten() {
            original.plan_branch(&mut plan);
        }
        plan.acquire(mode, |held| {
            let cells = [source.cell(held)?, target.cell(held)?];
            if let Some([read_control, write_control]) = controls {
                self.check_maintenance_access_locked(held, read.held, read_control)?;
                destination.check_maintenance_access_locked(held, write.held, write_control)?;
            }
            apply(held, cells)
        })?
    }

    /// Prepare one Read/Write copy between two exact, separately
    /// quiescent maintained Cells. Neither side is published on rejection.
    pub fn prepare_copy(
        &self,
        read: MaintenanceSlice<impl Into<MaintenanceControl>>,
        destination: &Self,
        write: MaintenanceSlice<impl Into<MaintenanceControl>>,
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<[AccessId; 2], Error> {
        let (read, read_control) = read.observe_control();
        let (write, write_control) = write.observe_control();
        let controls = [read_control, write_control];
        self.with_copy::<{ 5 + 4 * HOLDING_TURNS }, _>(
            destination,
            [read, write],
            receiver,
            Some(controls),
            [None; 2],
            mode,
            |held, cells| {
                let [read_boundary, write_boundary] = [read, write].map(|slice| ContentBoundary {
                    held: slice.held,
                    maintenance: slice.round,
                    after: slice.after,
                });
                let read_cancellation = self.plan_content_access_locked(held, read_boundary)?;
                let write_cancellation =
                    destination.plan_content_access_locked(held, write_boundary)?;
                if read.range.length() != write.range.length() {
                    return Err(Error::Scope);
                }
                let accesses = receiver.0.prepare(
                    held,
                    [Side::new(self, read), Side::new(destination, write)],
                    cells,
                    [Rights::READ, Rights::WRITE],
                    MaintenanceReceiver::Copy(receiver),
                )?;
                self.publish_content_access_locked(held, read_boundary, read_cancellation);
                destination.publish_content_access_locked(held, write_boundary, write_cancellation);
                Ok(accesses)
            },
        )
    }

    /// Revalidate both actual physical grants and preparations before
    /// transferring either original working mapping into the receiver.
    pub fn accept_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        controls: [impl Into<MaintenanceControl>; 2],
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let controls = controls.map(Into::into);
        let slices = receiver.slices(accesses)?;
        if slices.map(|slice| slice.control)
            != controls.map(|control| control.reference().physical())
        {
            return Err(Error::Scope);
        }
        self.with_copy::<{ 5 + 4 * HOLDING_TURNS }, _>(
            destination,
            slices,
            receiver,
            Some(controls),
            [None; 2],
            mode,
            |held, cells| {
                Ok(receiver
                    .0
                    .accept(held, cells, accesses, MaintenanceReceiver::Copy(receiver))?)
            },
        )
    }

    pub fn cancel_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_copy(destination, accesses, receiver, true, mode)
    }

    /// Settle both original accepted uses after actual copy completion.
    /// Their independent next synchronization boundaries are retained in
    /// the respective Cells, even after ordinary Flat or grant closure.
    pub fn finish_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        receiver: &'static MaintenanceCopy,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_copy(destination, accesses, receiver, false, mode)
    }

    fn settle_copy(
        &self,
        destination: &Self,
        accesses: [AccessId; 2],
        receiver: &'static MaintenanceCopy,
        cancel: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if receiver.replay([self.id, destination.id], accesses, cancel)? {
            return Ok(());
        }
        let attempt = (|| {
            let slices = receiver.slices(accesses)?;
            let registrations = receiver.0.registrations(accesses)?;
            self.with_copy::<7, _>(
                destination,
                slices,
                receiver,
                None,
                registrations,
                mode,
                |held, cells| {
                    Ok(receiver.0.settle(
                        held,
                        cells,
                        accesses,
                        MaintenanceReceiver::Copy(receiver),
                        cancel,
                        registrations,
                    )?)
                },
            )
        })();
        if attempt.is_err() && receiver.replay([self.id, destination.id], accesses, cancel)? {
            return Ok(());
        }
        attempt
    }
}
