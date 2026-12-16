//! Both roots use one protected origin and the same original binding.
use super::{Grant, Owner, ReceiptRights, Reference, Relation, Role, Slot};
use crate::{
    basis::{
        cage::{self, CageOwner, InitialDelivery, InitialReceive, ObjectSlot},
        pend::{self, BranchRevoker, PendPool},
        unit::ExecutionBindingId,
    },
    utils::sync::treaty::{TurnAccess, TurnPlan},
};

pub(crate) struct Founded<S: 'static, R> {
    pub(crate) owner: Owner<S>,
    pub(crate) route: BranchRevoker,
    pub(crate) receipt: BranchRevoker,
    pub(crate) observer: Option<BranchRevoker>,
    pub(crate) result: R,
}

pub(in crate::basis) struct FoundingSeal(());

/// The actual target's two installed positions and the provider's original
/// publish/return custody. Preparation consumes no root.
pub(crate) struct Prepared<'a, S: 'static> {
    issuer: &'a CageOwner,
    position: &'static ObjectSlot<Relation<S>>,
    records: &'static PendPool<Grant<S>>,
    pair: [InitialDelivery; 2],
    rights: ReceiptRights,
    observer: Option<(InitialDelivery, ExecutionBindingId, ReceiptRights)>,
}

impl<'a, S: Send> Prepared<'a, S> {
    pub(crate) fn plan_pair(
        issuer: &CageOwner,
        position: &'static Slot<S>,
        records: &'static PendPool<Grant<S>>,
        plan: &mut TurnPlan<'_, '_>,
    ) {
        position.0.plan_publication(issuer.directory(), plan);
        records.plan_publication(plan);
    }
    pub(crate) fn new(
        issuer: &'a CageOwner,
        position: &'static Slot<S>,
        records: &'static PendPool<Grant<S>>,
        receiver: &CageOwner,
        consent: InitialReceive,
        rights: ReceiptRights,
    ) -> Result<Self, cage::Error> {
        Self::at(
            issuer,
            position,
            records,
            receiver.reference(),
            consent,
            rights,
        )
    }

    pub(crate) fn at(
        issuer: &'a CageOwner,
        position: &'static Slot<S>,
        records: &'static PendPool<Grant<S>>,
        receiver: cage::CageLocator,
        consent: InitialReceive,
        rights: ReceiptRights,
    ) -> Result<Self, cage::Error> {
        Ok(Self {
            issuer,
            position: &position.0,
            records,
            pair: receiver.pair_positions(consent)?,
            rights,
            observer: None,
        })
    }

    pub(crate) fn with_observer(
        mut self,
        receiver: &CageOwner,
        consent: InitialReceive,
        audience: ExecutionBindingId,
        rights: ReceiptRights,
    ) -> Result<Self, cage::Error> {
        let delivery = receiver.initial_delivery(consent, 0)?;
        if delivery.count() != 1 {
            return Err(cage::Error::TypeMismatch);
        }
        self.observer = Some((delivery, audience, rights));
        Ok(self)
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.position
            .plan_publication(self.issuer.directory(), plan);
        self.records.plan_publication(plan);
        self.pair[0].plan(plan);
        if let Some((observer, _, _)) = self.observer {
            observer.plan(plan);
        }
    }

    /// Ask the provider for its state only after all positions, records
    /// and the exact object generation have passed preflight.
    pub(crate) fn found<R, E: From<cage::Error> + From<pend::Error>>(
        self,
        held: &mut TurnAccess<'_>,
        binding: ExecutionBindingId,
        prepare: impl FnOnce() -> Result<(S, R), E>,
    ) -> Result<Founded<S, R>, E> {
        let [route, receipt] = self.pair;
        let roots = 2 + usize::from(self.observer.is_some());
        let (publication, (reference, route, receipt, observer, result)) =
            self.position.publish_group(
                self.issuer.directory(),
                held,
                roots,
                |held, _| {
                    route.check(held)?;
                    receipt.check(held)?;
                    if let Some((observer, audience, _)) = self.observer {
                        if audience == binding {
                            return Err(cage::Error::WrongAudience.into());
                        }
                        observer.check(held)?;
                    }
                    self.records.check_publications(held, roots)?;
                    prepare()
                },
                |held, group, origin, (state, result)| {
                    let reference = Reference {
                        storage: self.position,
                        origin,
                    };
                    let (_, route_revoker) = route.issue_root(
                        held,
                        self.records,
                        Grant {
                            reference,
                            role: Role::Route,
                        },
                        group,
                    );
                    let (_, receipt_revoker) = receipt.issue_root(
                        held,
                        self.records,
                        Grant {
                            reference,
                            role: Role::Receipt {
                                rights: self.rights,
                                audience: binding,
                            },
                        },
                        group,
                    );
                    let observer_revoker = self.observer.map(|(observer, audience, rights)| {
                        let (_, revoker) = observer.issue_root(
                            held,
                            self.records,
                            Grant {
                                reference,
                                role: Role::Receipt { rights, audience },
                            },
                            group,
                        );
                        observer.publish_receipt(held, group);
                        revoker
                    });
                    receipt.publish_receipt(held, group);

                    (
                        Relation {
                            original: binding,
                            state,
                        },
                        (
                            reference,
                            route_revoker,
                            receipt_revoker,
                            observer_revoker,
                            result,
                        ),
                    )
                },
                FoundingSeal(()),
            )?;
        Ok(Founded {
            owner: Owner {
                publication,
                reference,
            },
            route,
            receipt,
            observer,
            result,
        })
    }
}
