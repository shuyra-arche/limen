//! Delivery installs only the exact grants retained by the payload.

use crate::{
    basis::{
        cell::CellPermit,
        flat::FlatPermit,
        pend::{self},
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};

use crate::basis::copy::{Bytes, Error};

use super::{PayloadRef, PublishedGrants, State};
/// The Payload retains the two exact private branch retirement duties.
pub(in crate::basis) struct PrivateSeal(());

impl PayloadRef {
    pub(crate) fn plan_delivery(
        self,
        plan: &mut TurnPlan<'_, '_>,
        bytes: bool,
    ) -> Result<(), Error> {
        self.plan(plan);
        if bytes {
            self.discover()?.plan_read(plan);
        } else {
            self.slot.select.plan_publication(plan);
            self.slot.read.plan_publication(plan);
        }
        Ok(())
    }

    pub(crate) fn copy_bytes(self, held: &mut TurnAccess<'_>) -> Result<Bytes, Error> {
        let snapshot = self.queued(held)?;
        let mut output = [0; crate::basis::copy::INLINE_BYTES];
        let chosen = output.get_mut(..self.length).ok_or(Error::Capacity)?;
        snapshot.read(held, snapshot.physical, snapshot.range, chosen)?;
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
        let (logical, physical) = match held
            .access(&self.slot.state)
            .expect("original Payload slot")
        {
            State::Queued(found, snapshot) if *found == self => {
                (snapshot.logical, snapshot.physical)
            }
            _ => return Err(Error::Gone),
        };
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
            read: Some(read),
        })
    }

    #[inline(never)]
    fn finish_delivery(self, held: &mut TurnAccess<'_>, grants: PublishedGrants) {
        let state = held
            .access(&self.slot.state)
            .expect("original Payload slot");
        let State::Queued(found, snapshot) = *state else {
            unreachable!("preflighted Payload");
        };
        assert!(found == self);
        *state = State::Delivered(self, snapshot, grants);
    }
}
