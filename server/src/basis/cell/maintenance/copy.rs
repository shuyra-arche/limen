//! Two original maintenance exceptions cooperate in one bounded byte copy.
//! Both cells are independently drained, synchronized and authorized.

use super::access::{MaintenanceSlice, Work, WorkPhase};
use crate::basis::cell::{AccessId, CellRef, Error, Rights, TurnAccess};

/// One resident receiver for the two exact original accepted accesses.
/// The ordered identities are [source, destination]. No byte borrow or
/// individual copy-side credential escapes this receiver.
#[must_use]
pub struct MaintenanceCopy(Option<[Work; 2]>);

impl MaintenanceCopy {
    pub const fn new() -> Self {
        Self(None)
    }

    pub fn observe(&self) -> Option<[AccessId; 2]> {
        self.0
            .as_ref()
            .map(|[source, destination]| [source.id(), destination.id()])
    }

    pub(in crate::basis) fn slices(
        &self,
        accesses: [AccessId; 2],
    ) -> Result<[MaintenanceSlice; 2], Error> {
        let [source, destination] = self.original(accesses)?;
        Ok([source.slice, destination.slice])
    }

    fn original(&self, accesses: [AccessId; 2]) -> Result<&[Work; 2], Error> {
        self.0
            .as_ref()
            .filter(|[source, destination]| [source.id(), destination.id()] == accesses)
            .ok_or(Error::Scope)
    }

    pub(in crate::basis) fn prepare(
        &mut self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; 2],
        slices: [MaintenanceSlice; 2],
    ) -> Result<[AccessId; 2], Error> {
        if self.0.is_some() {
            return Err(Error::Occupied);
        }
        let [source, destination] = cells;
        let [read, write] = slices;
        if source.id() == destination.id()
            || source.physical().overlaps(destination.physical())
            || read.range.length() != write.range.length()
        {
            return Err(Error::Scope);
        }
        // Preflight both real exception slots and original grants before
        // publishing either. The original cells stay jointly protected.
        let read = source.plan_access(held, read, Rights::READ)?;
        let write = destination.plan_access(held, write, Rights::WRITE)?;
        let read = source.publish_access(held, read);
        let write = destination.publish_access(held, write);
        let ids = [read.id(), write.id()];
        self.0 = Some([read, write]);
        Ok(ids)
    }

    pub(in crate::basis) fn accept(
        &mut self,
        held: &mut TurnAccess<'_>,
        [source, destination]: [CellRef; 2],
        accesses: [AccessId; 2],
    ) -> Result<(), Error> {
        let [read, write] = self.original(accesses)?;
        source.check_acceptance(held, read)?;
        destination.check_acceptance(held, write)?;
        let [read, write] = self.0.as_mut().expect("original prepared copy");
        source.accept_work(held, read);
        destination.accept_work(held, write);
        Ok(())
    }

    /// Execute the already accepted bounded copy, outside ordinary Turns.
    /// Both original storage mappings remain with this exact receiver
    /// until actual settlement. Completed copies are not replayed.
    ///
    /// # Safety
    /// Maintain the original coherent Normal RAM qualification, stable
    /// mappings and exclusion of every conflicting software/hardware
    /// access to both cells. Their physical ranges must not alias.
    pub unsafe fn copy(&mut self, accesses: [AccessId; 2]) -> Result<(), Error> {
        self.original(accesses)?;
        let [read, write] = self.0.as_mut().expect("original copy");
        let WorkPhase::Accepted {
            storage: source,
            completed: read_done,
        } = &mut read.phase
        else {
            return Err(Error::Access);
        };
        let WorkPhase::Accepted {
            storage: destination,
            completed: write_done,
        } = &mut write.phase
        else {
            return Err(Error::Access);
        };
        if *read_done != *write_done {
            return Err(Error::Access);
        }
        if !*read_done {
            unsafe { source.copy_range(read.slice.range, destination, write.slice.range) };
            *read_done = true;
            *write_done = true;
        }
        Ok(())
    }

    pub(in crate::basis) fn settle(
        &mut self,
        held: &mut TurnAccess<'_>,
        [source, destination]: [CellRef; 2],
        accesses: [AccessId; 2],
        cancel: bool,
    ) -> Result<(), Error> {
        let [read, write] = self.original(accesses)?;
        source.check_settlement(held, read, cancel)?;
        destination.check_settlement(held, write, cancel)?;
        let [read, write] = self.0.take().expect("original settled copy");
        source.settle_work(held, read);
        destination.settle_work(held, write);
        Ok(())
    }
}

impl Default for MaintenanceCopy {
    fn default() -> Self {
        Self::new()
    }
}
