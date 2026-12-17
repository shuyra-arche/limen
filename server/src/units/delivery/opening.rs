//! One independently prepaid business Route. The target Unit is fixed by
//! the provider. A caller can neither nominate a Unit nor supply its identity.
use super::{
    Domain, Provider, Role,
    receive::{Destination, Exports},
};
use crate::{
    basis::{
        cage::{CageOwner, Published},
        pend::{
            PendPool,
            role::{Class, Target},
        },
        unit::UnitId,
    },
    cross::continuation::ExecutionEntry,
    units::request::{
        self, Contract, Decision, Grant, PreparedRoute, ReceiptRights, Rejection, RouteAccess,
        RouteSlot, reject_cage, reject_pend,
    },
    utils::sync::treaty::{TurnAccess, TurnPlan},
};
use limen_treaty::units::delivery::{CAGE, COPY, RequestKey};
use metal::memory::mmu::internal::supports_user_buffer;

pub struct Opening {
    pub domain: Domain,
    pub provision: Published<Target>,
    pub target: Published<Target>,
    pub unit: UnitId,
    pub issuer: &'static CageOwner,
    pub slot: &'static RouteSlot,
    pub records: &'static PendPool<Grant>,
}

impl<const N: usize, const R: usize, const H: usize> Provider<N, R, H> {
    /// Transfer the sole control and retirement obligation to this provider's
    /// dispatcher. The RouteSlot remains busy until actual retirement.
    pub fn take_opened(&self) -> Result<Option<RouteAccess>, request::Error> {
        Ok(self.opened.acquire(Option::take)?)
    }
    pub(super) fn check_open(&self, contract: u64, key: RequestKey) -> Result<(), Rejection> {
        let opening = self.opening.as_ref().ok_or(Rejection::Unsupported)?;
        if contract
            != match opening.domain {
                Domain::Cage => CAGE,
                Domain::Copy => COPY,
            }
            || key.route[1] != self.routes(opening.domain).supply.namespace()
            || key.route[0] == 0
        {
            return Err(Rejection::Denied);
        }
        Ok(())
    }
    pub(super) fn plan_open<'a>(
        &'a self,
        domain: Domain,
        plan: &mut TurnPlan<'a, '_>,
    ) -> Result<(), Rejection> {
        let opening = self.opening.as_ref().ok_or(Rejection::Unsupported)?;
        if opening.domain != domain {
            return Err(Rejection::Denied);
        }
        opening.provision.plan_role(plan);
        opening.target.plan_role(plan);
        plan.include(&self.opened);
        self.routes(domain).supply.plan(plan);
        PreparedRoute::plan_pair(opening.issuer, opening.slot, opening.records, plan);
        Ok(())
    }

    pub(super) fn live_target(
        &self,
        held: &mut TurnAccess<'_>,
        domain: Domain,
    ) -> Result<(crate::basis::cage::BindingRef, bool), Rejection> {
        let opening = self.opening.as_ref().ok_or(Rejection::Unsupported)?;
        let routes = self.routes(domain);
        let proof = routes.call_cage(held, opening.unit, self.owner)?;
        let (binding, _) = held
            .access(&routes.units.state)
            .unwrap()
            .live(opening.unit)
            .map_err(|_| Rejection::Stale)?;
        if !matches!(binding.entry, ExecutionEntry::User8004(_)) {
            return Err(Rejection::Denied);
        }
        let inspect = supports_user_buffer() && binding.memory.native().is_some();
        Ok((proof, inspect))
    }
    pub(super) fn open_held(
        &self,
        held: &mut TurnAccess<'_>,
        domain: Domain,
        key: RequestKey,
        origin: crate::basis::unit::ExecutionBindingId,
        receive_key: u64,
        provision: Role,
        target: Role,
        (proof, inspect): (crate::basis::cage::BindingRef, bool),
    ) -> Result<Decision, Rejection> {
        let opening = self.opening.as_ref().ok_or(Rejection::Unsupported)?;
        if opening.domain != domain {
            return Err(Rejection::Denied);
        }
        opening
            .provision
            .role_held(held, provision, Class::new(0x1000, 1).unwrap())
            .map_err(reject_cage)?;
        opening
            .target
            .role_held(held, target, Class::new(0x1000, 2).unwrap())
            .map_err(reject_cage)?;
        let (slot, entry) = held.access(&self.receives).unwrap().get(receive_key)?;
        let Destination::Open(receive, expected) = entry.destination else {
            return Err(Rejection::Denied);
        };
        let routes = self.routes(domain);
        if key != expected || proof != entry.binding {
            return Err(Rejection::Denied);
        }
        if held.access(&self.opened).unwrap().is_some() {
            return Err(Rejection::Capacity);
        }
        let handles = self
            .owner
            .pending_pair(held, receive)
            .map_err(reject_cage)?;
        self.owner.check_exports(held, 2).map_err(reject_cage)?;
        let prepared = PreparedRoute::at(
            opening.issuer,
            opening.slot,
            opening.records,
            self.owner,
            receive,
            ReceiptRights::FULL,
        )
        .map_err(reject_cage)?;
        let contract = match domain {
            Domain::Cage => Contract::Cage,
            Domain::Copy => Contract::Copy,
        };
        let (access, _) = prepared
            .publish(
                held,
                &routes.supply,
                opening.unit.binding(),
                contract,
                inspect,
            )
            .map_err(|e| match e {
                request::Error::Cage(e) => reject_cage(e),
                request::Error::Pend(e) => reject_pend(e),
                request::Error::IdentityExhausted => Rejection::Capacity,
                _ => Rejection::Denied,
            })?;
        let id = access.id().words();
        let handles = handles.map(|h| self.owner.export_installed(held, h).word());
        held.access(&self.receives).unwrap().publish(
            slot,
            receive_key,
            key,
            origin,
            Exports {
                handles,
                ..Exports::default()
            },
        );
        *held.access(&self.opened).unwrap() = Some(access);
        Ok(Decision::Pair(id))
    }
}
