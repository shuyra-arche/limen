//! Actual native departure and settlement of the original Occupancy.
use super::Error;
use crate::cross::continuation::{
    Current, UnitPool, check_dispatchers, current::Running, local, with_unit_room,
};
use crate::{
    basis::{
        room::{LeaveDestination, Occupancy, Room},
        unit::End,
    },
    metal::processor::treaty::DispatchSet,
};

impl Current {
    /// Yield the processor. Success is returned after a new dispatch resumes this
    /// continuation.
    pub fn yield_now(&mut self) -> Result<(), Error> {
        if self.is_funded() {
            return Err(Error::Unsupported);
        }
        self.leave(None)
    }

    pub(in crate::cross) fn leave(&self, end: Option<u64>) -> Result<(), Error> {
        self.leave_end(end.map(|value| End::Returned { value }))
    }

    pub(in crate::cross) fn leave_end(&self, end: Option<End>) -> Result<(), Error> {
        let running = self.running()?;
        running.check_leave()?;
        let Running {
            local, occupancy, ..
        } = running;
        let context = with_unit_room(self.units, self.room, |units, room| {
            if let Some(context) = units.stopping_stack(self.id())? {
                room.request_leave(occupancy, LeaveDestination::Release)?;
                return Ok::<_, Error>(context);
            }
            let (_, context) = units.live(self.id())?;
            let destination = if end.is_some() {
                LeaveDestination::Release
            } else {
                LeaveDestination::Ready
            };
            room.request_leave(occupancy, destination)?;
            if let Some(end) = end {
                units
                    .begin_end(self.id(), end)
                    .expect("validated live Unit");
            }
            Ok(context)
        })?;
        // The returning continuation does not use the previous local
        // execution handle or occupancy after the actual machine transfer.
        unsafe { local.leave(occupancy, context) };
        Ok(self.admit_resumed()?)
    }
}

pub fn vacate(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
) -> Result<(), Error> {
    check_dispatchers(room, dispatchers)?;
    room.check_scope(occupancy.unit().scope())?;
    let (_, local) = local(dispatchers.records)?;
    if let Some(receipt) = local
        .stopped()
        .filter(|receipt| receipt.occupancy() == occupancy && receipt.discarded())
    {
        return with_unit_room(units, room, |units, room| {
            room.check_unfunded(occupancy)?;
            units.live(occupancy.unit())?;
            // The terminal machine return has already left the discarded
            // stack. In the same Turn, close the Unit and its original
            // admission so there is no later entry to that continuation.
            room.request_leave(occupancy, LeaveDestination::Release)?;
            units
                .begin_end(occupancy.unit(), End::Cancelled)
                .expect("original live Unit");
            room.vacate(receipt).expect("original terminal departure");
            local.settle(receipt);
            Ok(())
        });
    }
    room.state.acquire(|room| {
        room.check_unfunded(occupancy)?;
        let receipt = local
            .stopped()
            .filter(|receipt| receipt.occupancy() == occupancy)
            .ok_or(Error::Busy)?;
        if receipt.page_fault().is_some() {
            return Err(Error::Busy);
        }
        if receipt.suspended() {
            room.request_leave(occupancy, LeaveDestination::Ready)?;
        }
        room.vacate(receipt)?;
        local.settle(receipt);
        Ok(())
    })?
}
