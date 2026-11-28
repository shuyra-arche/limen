//! Two original maintenance exceptions cooperate in one bounded byte copy.
//! Both Cells are independently drained, synchronized and authorized.

use super::{
    MaintenanceControl,
    access::{MaintenanceOutcome, MaintenanceReceiver, ObservedSlice, Resident},
};
use crate::{
    basis::{
        cell::{AccessId, CellRef, Error, Rights, TurnAccess},
        flat::FlatId,
    },
    metal::sync::treaty::TurnPlan,
};

/// The permanent receiver for a pair of original accesses and its terminal
/// receipt. The ordered identities are [source, destination].
pub struct MaintenanceCopy(Resident<2>);

impl MaintenanceCopy {
    pub const fn new() -> Self {
        Self(Resident::new())
    }

    pub(in crate::basis) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<[AccessId; 2]>, Error> {
        self.0.observe()
    }

    /// Discover the exact pair from either of its original registered sides.
    /// A reused receiver does not return the pair of a later operation.
    pub fn original_pair(&self, side: AccessId) -> Result<[AccessId; 2], Error> {
        self.0.original_operation(side)
    }

    pub fn receipt(&self, accesses: [AccessId; 2]) -> Result<Option<MaintenanceOutcome>, Error> {
        self.0.receipt(accesses)
    }

    pub fn acknowledge(&self, accesses: [AccessId; 2]) -> Result<(), Error> {
        self.0.acknowledge(accesses)
    }

    pub(in crate::basis) fn slices(
        &self,
        accesses: [AccessId; 2],
    ) -> Result<[ObservedSlice; 2], Error> {
        self.0.slices(accesses)
    }

    pub(in crate::basis) fn replay(
        &self,
        flats: [FlatId; 2],
        accesses: [AccessId; 2],
        cancel: bool,
    ) -> Result<bool, Error> {
        self.0.replay(accesses, cancel, |slices| {
            flats == slices.map(|slice| slice.held.flat)
        })
    }

    pub(in crate::basis) fn prepare(
        &'static self,
        held: &mut TurnAccess<'_>,
        [source, destination]: [CellRef; 2],
        [read, write]: [ObservedSlice; 2],
        [read_control, write_control]: [MaintenanceControl; 2],
    ) -> Result<[AccessId; 2], Error> {
        self.0.check_empty(held)?;
        if source.id() == destination.id()
            || source.physical().overlaps(destination.physical())
            || read.range.length() != write.range.length()
        {
            return Err(Error::Scope);
        }
        // Preflight both real exception slots and original grants before
        // publishing either. The original Cells stay jointly protected.
        let read = source.plan_access(held, read, read_control, Rights::READ)?;
        let write = destination.plan_access(held, write, write_control, Rights::WRITE)?;
        let receiver = MaintenanceReceiver::Copy(self);
        let read = source.publish_access(held, read, receiver);
        let write = destination.publish_access(held, write, receiver);
        Ok(self.0.publish(held, [read, write]))
    }

    pub(in crate::basis) fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; 2],
        accesses: [AccessId; 2],
        controls: [MaintenanceControl; 2],
    ) -> Result<(), Error> {
        self.0.accept(
            held,
            cells,
            accesses,
            controls,
            MaintenanceReceiver::Copy(self),
        )
    }

    /// Execute the accepted copy outside all ordinary Turns. The resident
    /// receiver still owns both retained mappings while bytes are copied.
    ///
    /// # Safety
    /// Maintain the original coherent Normal RAM qualification, stable
    /// mappings and exclusion of every conflicting software/hardware
    /// access to both Cells. Their physical ranges must not alias.
    pub unsafe fn copy(&'static self, accesses: [AccessId; 2]) -> Result<(), Error> {
        if let Some([source, destination]) = self.0.claim(accesses)? {
            unsafe { source.copy_to(destination) };
            self.0.complete();
        }
        Ok(())
    }

    pub(in crate::basis) fn settle(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; 2],
        accesses: [AccessId; 2],
        cancel: bool,
    ) -> Result<(), Error> {
        self.0.settle(
            held,
            cells,
            accesses,
            MaintenanceReceiver::Copy(self),
            cancel,
        )
    }
}

impl Default for MaintenanceCopy {
    fn default() -> Self {
        Self::new()
    }
}
