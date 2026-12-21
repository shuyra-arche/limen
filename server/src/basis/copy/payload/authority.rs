//! Select and read the exact live delivered payload.

use crate::{
    basis::{
        hold::{FlatPermit, snapshot::Snapshot},
        material::CellPermit,
    },
    utils::sync::treaty::{TurnAccess, TurnPlan},
};
use metal::model::{ByteOffset, ByteRange};

use crate::basis::copy::Error;

use super::{PayloadRef, State};

impl PayloadRef {
    pub(crate) fn plan_read(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan(plan);
        self.slot.state.acquire(|state| match *state {
            State::Pending((id, _)) | State::Ready((id, _, _)) if id == self.message => Ok(()),
            _ => Err(Error::Gone),
        })??;
        self.slot.placement.plan_read(plan);
        Ok(())
    }

    pub(crate) fn select(
        self,
        held: &mut TurnAccess<'_>,
        permit: FlatPermit,
        offset: usize,
        length: usize,
    ) -> Result<crate::basis::hold::HeldAt, Error> {
        let range = self.window(offset, length)?;
        let original = self.live(held)?;
        Ok(original.check_select(permit, range)?)
    }

    pub(crate) fn read(
        self,
        held: &mut TurnAccess<'_>,
        permit: CellPermit,
        offset: usize,
        output: &mut [u8],
    ) -> Result<(), Error> {
        if output.len() > crate::basis::copy::INLINE_BYTES {
            return Err(Error::Scope);
        }
        let range = self.window(offset, output.len())?;
        let snapshot = self.live(held)?;
        self.slot
            .placement
            .read(held, &snapshot, permit, range, output)?;
        Ok(())
    }

    fn window(self, offset: usize, length: usize) -> Result<ByteRange, Error> {
        let end = offset.checked_add(length).ok_or(Error::Scope)?;
        if end > self.length {
            return Err(Error::Scope);
        }
        ByteRange::new(ByteOffset::new(offset as u64), ByteOffset::new(end as u64))
            .ok_or(Error::Scope)
    }

    fn live(self, held: &mut TurnAccess<'_>) -> Result<Snapshot, Error> {
        let state = *held
            .access(&self.slot.state)
            .expect("original Payload slot");
        match state {
            State::Ready((id, original, _)) if id == self.message => Ok(original),
            _ => Err(Error::Gone),
        }
    }
}
