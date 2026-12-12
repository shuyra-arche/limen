//! The issuer owns one reusable target position. A fresh issuer cannot
//! authorize a resource already assigned to another issuer.

use super::{Limit, RolePermit, Target};
use crate::{
    basis::{
        cage::{
            CageOwner, Directory, Error, InitialReceive, ObjectSlot, Published, ReturnedObject,
        },
        pend::{BranchRevoker, PendPool},
    },
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

pub(in crate::basis) struct FoundingSeal(());

pub struct Issuer {
    slot: ObjectSlot<Target>,
    ceiling: Limit,
}

impl Issuer {
    /// Provision a distinct owner-local slot. The resource owner retains this
    /// issuer across reuse. No caller-provided number can select an old slot.
    pub const fn new(ceiling: Limit) -> Self {
        Self {
            slot: ObjectSlot::new(),
            ceiling,
        }
    }

    /// Publish one target and its first branch in the receiver's exact
    /// single-position Initial group. All fallible work precedes publication.
    pub fn publish(
        &'static self,
        home: Directory<'_>,
        records: &'static PendPool<RolePermit>,
        receiver: &CageOwner,
        receive: InitialReceive,
        limit: Limit,
        mode: TurnMode,
    ) -> Result<(Published<Target>, BranchRevoker), Error> {
        let delivery = receiver.initial_delivery(receive, 0)?;
        if delivery.count() != 1 {
            return Err(Error::TypeMismatch);
        }
        // Home and optional authority, custody, root, pool and receiving Cage.
        let mut work = TurnWorkspace::<6>::new();
        let mut plan = work.plan();
        self.slot.plan_publication(home, &mut plan);
        records.plan_publication(&mut plan);
        delivery.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.slot.publish_group(
                home,
                held,
                1,
                |held, _| {
                    if !self.ceiling.includes(limit) {
                        return Err(Error::WrongAudience);
                    }
                    delivery.check(held)?;
                    records.check_publications(held, 1)?;
                    Ok::<_, Error>(Target { class: limit.class })
                },
                |held, group, origin, target| {
                    let permit = RolePermit {
                        origin,
                        distribution: limit.distribution,
                    };
                    let (_, revoker) = delivery.issue_root(held, records, permit, group);
                    delivery.publish_receipt(held, group);
                    (target, revoker)
                },
                FoundingSeal(()),
            )
        })?
    }

    pub fn returned(&'static self) -> Result<Option<ReturnedObject<Target>>, Error> {
        self.slot.returned()
    }
}
