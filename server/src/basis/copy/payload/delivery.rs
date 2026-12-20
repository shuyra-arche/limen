//! Delivery installs only the exact grants retained by the payload.

use crate::{
    basis::{flat::FlatPermit, material::CellPermit, pend},
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

use crate::basis::copy::{Bytes, Error};

use super::{PayloadRef, PublishedGrants};
/// The Payload retains the two exact private branch retirement duties.
pub(in crate::basis) struct PrivateSeal(());

impl PayloadRef {
    pub(crate) fn plan_delivery(
        self,
        plan: &mut TurnPlan<'_, '_>,
        bytes: bool,
    ) -> Result<(), Error> {
        if bytes {
            self.plan_read(plan)?;
        } else {
            self.plan(plan);
            self.slot.select.plan_publication(plan);
            self.slot.read.plan_publication(plan);
        }
        Ok(())
    }

    pub(crate) fn copy_bytes(self, held: &mut TurnAccess<'_>) -> Result<Bytes, Error> {
        let snapshot = self.queued(held)?;
        let mut output = [0; crate::basis::copy::INLINE_BYTES];
        let chosen = output.get_mut(..self.length).ok_or(Error::Capacity)?;
        self.slot.placement.read(
            held,
            &snapshot,
            snapshot.physical(),
            snapshot.physical().snapshot_slice().bytes,
            chosen,
        )?;
        Bytes::from_slice(chosen)
    }

    /// Install both preflighted roots and retain their exact branches for retirement.
    pub(in crate::basis) fn deliver(
        self,
        held: &mut TurnAccess<'_>,
        positions: [pend::PreparedPosition; 2],
        _seal: impl crate::basis::qualification::PayloadReceive,
    ) -> Result<(), Error> {
        let grants = self.issue_delivery_grants(held, positions)?;
        self.finish_delivery(held, grants);
        Ok(())
    }

    // Only the two actual authorizations are carried into root issuance.
    // The completed Payload state is constructed after that issuance returns,
    // not in the same large Debug frame.
    #[inline(never)]
    fn issue_delivery_grants(
        self,
        held: &mut TurnAccess<'_>,
        positions: [pend::PreparedPosition; 2],
    ) -> Result<PublishedGrants, Error> {
        let [select, read] = positions;
        let snapshot = self.queued(held)?;
        let (logical, physical) = (snapshot.select(), snapshot.physical());
        select.check::<FlatPermit>(held)?;
        read.check::<CellPermit>(held)?;
        self.slot.select.check_publications(held, 1)?;
        self.slot.read.check_publications(held, 1)?;
        let select = self
            .slot
            .select
            .issue_private_root(held, select, logical, PrivateSeal(()))
            .expect("preflighted Flat grant supply");
        let read = self
            .slot
            .read
            .issue_private_root(held, read, physical, PrivateSeal(()))
            .expect("preflighted Cell grant supply");
        Ok(PublishedGrants {
            select: Some(select),
            read,
        })
    }

    #[inline(never)]
    fn finish_delivery(self, held: &mut TurnAccess<'_>, grants: PublishedGrants) {
        let state = held
            .access(&self.slot.state)
            .expect("original Payload slot");
        let (id, snapshot) = *state.pending().expect("preflighted Payload");
        assert_eq!(id, self.message);
        state.resolve((id, snapshot, grants));
    }
}
