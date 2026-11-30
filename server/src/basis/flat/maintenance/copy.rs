//! Two independently authorized and physically disjoint maintenance sides.

use super::super::{ContentBoundary, Error, Flat, FlatId};
use super::{
    MaintenanceControl, MaintenanceOutcome, MaintenanceReceiver, MaintenanceSlice,
    access::{ObservedSlice, Resident, Side},
};
use crate::{
    basis::{
        cell::{self, AccessId, CellRef, Rights},
        pend::HOLDING_TURNS,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

#[cfg(test)]
#[path = "../../../../tests/basis/flat/maintenance_copy.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::while_copy_executing;

/// A permanent ordered [source, destination] receiver and its exact history.
pub struct MaintenanceCopy(Resident<2>);

impl MaintenanceCopy {
    pub const fn new() -> Self {
        Self(Resident::new())
    }

    fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<[AccessId; 2]>, cell::Error> {
        self.0.observe()
    }

    pub fn original_pair(&self, side: AccessId) -> Result<[AccessId; 2], cell::Error> {
        self.0.original_operation(side)
    }

    pub fn receipt(
        &self,
        accesses: [AccessId; 2],
    ) -> Result<Option<MaintenanceOutcome>, cell::Error> {
        self.0.receipt(accesses)
    }

    pub fn acknowledge(&self, accesses: [AccessId; 2]) -> Result<(), cell::Error> {
        self.0.acknowledge(accesses)
    }

    pub(super) fn recover(
        &'static self,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MaintenanceOutcome, cell::Error> {
        self.0
            .recover(access, MaintenanceReceiver::Copy(self), mode)
    }

    fn slices(&self, accesses: [AccessId; 2]) -> Result<[ObservedSlice; 2], cell::Error> {
        self.0.slices(accesses)
    }

    fn replay(
        &self,
        flats: [FlatId; 2],
        accesses: [AccessId; 2],
        cancel: bool,
    ) -> Result<bool, cell::Error> {
        self.0.replay(accesses, cancel, |sides| {
            flats == sides.map(|side| side.held.flat)
        })
    }

    /// Copy the exact accepted spans outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the admitted coherent-RAM mappings and exclude all
    /// conflicting access to either non-aliasing extent.
    pub unsafe fn copy(&'static self, accesses: [AccessId; 2]) -> Result<(), cell::Error> {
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
    fn with_copy<R>(
        &self,
        destination: &Self,
        slices: [ObservedSlice; 2],
        receiver: &'static MaintenanceCopy,
        controls: Option<[MaintenanceControl; 2]>,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, [CellRef; 2]) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let [read, write] = slices;
        let source = self.reference(read.held)?;
        let target = destination.reference(write.held)?;
        if source.id() == target.id() || source.physical().overlaps(target.physical()) {
            return Err(Error::Scope);
        }
        // Two Flats, two Cells, two physical grant positions, one receiver,
        // and both independent full logical holding paths.
        let mut workspace = TurnWorkspace::<{ 7 + 2 * HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("source Flat");
        plan.insert(&destination.slot.state)
            .expect("destination Flat");
        source.slot().plan(&mut plan);
        target.slot().plan(&mut plan);
        receiver.plan(&mut plan);
        if let Some([read_control, write_control]) = controls {
            read.authority.plan_disposition(&mut plan);
            write.authority.plan_disposition(&mut plan);
            read_control.plan(&mut plan)?;
            write_control.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            for (side, (flat, slice, original)) in
                [(self, read, source), (destination, write, target)]
                    .into_iter()
                    .enumerate()
            {
                let state = flat.locked(held)?;
                if state.original(slice.held)?.cell.id() != original.id() {
                    return Err(Error::Scope);
                }
                if let Some(controls) = controls {
                    flat.check_maintenance_access_locked(held, slice.held, controls[side])?;
                }
            }
            apply(held, [source, target])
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
        self.with_copy(
            destination,
            [read, write],
            receiver,
            Some(controls),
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
                    return Err(cell::Error::Scope.into());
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

    /// Revalidate both actual direct grants and preparations before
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
        self.with_copy(
            destination,
            slices,
            receiver,
            Some(controls),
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
        let slices = match receiver.slices(accesses) {
            Ok(slices) => slices,
            Err(error) => {
                if receiver.replay([self.id, destination.id], accesses, cancel)? {
                    return Ok(());
                }
                return Err(error.into());
            }
        };
        self.with_copy(destination, slices, receiver, None, mode, |held, cells| {
            Ok(receiver.0.settle(
                held,
                cells,
                accesses,
                MaintenanceReceiver::Copy(receiver),
                cancel,
            )?)
        })
    }
}
