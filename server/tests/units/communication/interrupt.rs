use super::*;
use crate::{
    basis::{
        cage::{CageOwner, CageStorage, LocalHandle, ObjectSlot},
        pend::{
            self, BranchRevoker, PendPool, RootSupply,
            role::{Issuer, Limit, RolePermit},
        },
        sign::{SignRights, TickGrants},
    },
    cross::holding::{CageSource, role},
    utils::{
        allocator::{fund_pend_pool, treaty::pool::Pool},
        sync::{local, treaty::TurnMode::Slow},
    },
};
use std::{boxed::Box, sync::Barrier, thread, vec::Vec};

type Source = InterruptSource<1>;

fn resident<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

struct Fixture {
    irq: &'static Source,
    owner: CageOwner,
    control: LocalHandle,
    revoke_control: BranchRevoker,
    tick: &'static Tick<1>,
    root: HoldingAccess<SignPermit>,
    raise: LocalHandle,
    revoke_raise: BranchRevoker,
    roles: &'static PendPool<RolePermit>,
    signs: &'static PendPool<SignPermit>,
    edges: &'static Pool<'static, pend::EdgeMaterial>,
}

impl Fixture {
    fn new(controller: u64) -> Self {
        let roles = resident(fund_pend_pool::<RolePermit>());
        let signs = resident(fund_pend_pool::<SignPermit>());
        let records = resident(PendPool::new(signs.records, roles.edges));
        let owner = resident(CageStorage::new()).create().unwrap();
        let limit = Limit::new(Source::class(), Limit::SHARE | Limit::DERIVE).unwrap();
        let issuer = resident(Issuer::new(limit));
        let initial = owner.reserve_initial(1).unwrap();
        let (target, revoke_control) = issuer
            .publish(
                owner.directory(),
                roles.supply,
                &owner,
                initial,
                limit,
                Slow,
            )
            .unwrap();
        let control = owner
            .receipts()
            .initial_result(initial)
            .unwrap()
            .unwrap()
            .as_slice()[0];
        owner.receipts().forget(initial).unwrap();
        let irq = resident(Source::new(PhysicalAddress::new(controller), 10, target));

        let supply = Tick::with_grants(
            Box::leak(Box::new(core::mem::MaybeUninit::uninit())),
            Box::leak(Box::new(TickGrants::<4>::new())),
        );
        let tick = supply.source();
        let root = supply
            .create_tick(
                owner.directory(),
                resident(ObjectSlot::new()),
                SignRights::ALL,
                RootSupply::new(records, resident(HoldingSlot::new())),
                Slow,
            )
            .unwrap()
            .holding;
        let (child, revoke_raise) = tick
            .derive_permit(
                root,
                records,
                resident(HoldingSlot::new()),
                SignRights::RAISE,
                Slow,
            )
            .unwrap();
        let receive = owner.reserve().unwrap();
        let raise = tick
            .transfer_permit_to_cage(child, &owner, receive, Slow)
            .unwrap();
        owner.receipts().forget(receive).unwrap();
        Self {
            irq,
            owner,
            control,
            revoke_control,
            tick,
            root,
            raise,
            revoke_raise,
            roles: roles.supply,
            signs: records,
            edges: roles.edges,
        }
    }

    fn cage(&self) -> CageSource<'_> {
        CageSource::from_owner(&self.owner)
    }

    fn bind(&self) -> Result<BindingId, Error> {
        self.irq.bind(
            (self.cage(), self.control),
            self.tick,
            (self.cage(), self.raise),
            Slow,
        )
    }

    fn lower(&self) -> bool {
        self.tick.lower_with_permit(self.root, Slow).unwrap()
    }
}

#[test]
fn either_cut_blocks_publication_before_the_sweep_and_both_share_close() {
    local::supply::<32>();
    for source_first in [true, false] {
        let f = Fixture::new(1);
        let free = f.edges.capacity().unwrap().free;
        let id = f.bind().unwrap();
        f.cage().release(f.control, Slow).unwrap();
        f.cage().release(f.raise, Slow).unwrap();
        f.irq.notify(id, Slow).unwrap();
        let (first, last) = if source_first {
            (&f.revoke_control, &f.revoke_raise)
        } else {
            (&f.revoke_raise, &f.revoke_control)
        };
        let cut = first.revoke().unwrap();
        assert_eq!(f.irq.inspect(id), Ok(Phase::Bound));
        assert!(f.lower());
        assert_eq!(
            f.irq.notify(id, Slow),
            Err(Error::Source(SourceError::Pend(pend::Error::Revoked)))
        );
        assert!(!f.lower());
        assert!(f.irq.advance_revocation(&cut, Slow).unwrap());
        assert_eq!(f.irq.inspect(id), Ok(Phase::Shutting));
        let other = last.revoke().unwrap();
        assert!(f.irq.advance_revocation(&other, Slow).unwrap());
        assert_eq!(f.edges.capacity().unwrap().free, free - 2);
        f.irq.retire_unprogrammed(id, Slow).unwrap();
        assert_eq!(f.edges.capacity().unwrap().free, free);
        assert_eq!(f.irq.inspect(id), Err(Error::Stale));
    }
}

#[test]
fn one_shared_edge_cannot_publish_half_a_binding() {
    local::supply::<32>();
    let f = Fixture::new(1);
    let mut reserved = Vec::new();
    while f.edges.capacity().unwrap().free > 1 {
        let mut slot = None;
        f.edges.reserve(&mut slot).unwrap();
        reserved.push(slot.unwrap());
    }
    assert!(matches!(
        f.bind(),
        Err(Error::Source(SourceError::Pend(pend::Error::Pool(
            crate::utils::allocator::treaty::pool::Error::Full
        ))))
    ));
    assert_eq!(f.edges.capacity().unwrap().free, 1);
    reserved.pop().unwrap().cancel().ok().unwrap();
    let id = f.bind().unwrap();
    assert_eq!(id, f.irq.identity(Generation::FIRST));
    assert_eq!(f.edges.capacity().unwrap().free, 0);
    f.irq.unbind((f.cage(), f.control), id, Slow).unwrap();
    f.irq.retire_unprogrammed(id, Slow).unwrap();
    for slot in reserved {
        slot.cancel().ok().unwrap();
    }
}

#[test]
fn only_the_original_controller_and_tick_can_authorize_the_binding() {
    local::supply::<32>();
    let f = Fixture::new(1);
    let other = Fixture::new(2);
    assert_ne!(f.irq.source(), other.irq.source());
    assert!(
        f.irq
            .bind((other.cage(), other.control), f.tick, f.root, Slow)
            .is_err()
    );
    assert!(
        f.irq
            .bind((f.cage(), f.control), other.tick, f.root, Slow)
            .is_err()
    );
    let (listen, _) = f
        .tick
        .derive_permit(
            f.root,
            f.signs,
            resident(HoldingSlot::new()),
            SignRights::LISTEN,
            Slow,
        )
        .unwrap();
    assert_eq!(
        f.irq.bind((f.cage(), f.control), f.tick, listen, Slow),
        Err(Error::Grant(GrantError::Rights))
    );
    let id = f.bind().unwrap();
    assert!(
        f.irq
            .unbind((other.cage(), other.control), id, Slow)
            .is_err()
    );
    assert_eq!(f.irq.retire_unprogrammed(id, Slow), Err(Error::Occupied));
    let other_id = other.bind().unwrap();
    assert_eq!(f.irq.notify(other_id, Slow), Err(Error::Stale));
    assert!(!f.lower());
}

#[test]
fn equal_irq_numbers_and_rounds_do_not_cross_source_or_history_positions() {
    local::supply::<32>();
    let first = Fixture::new(1);
    let other = Fixture::new(1);
    let free = first.edges.capacity().unwrap().free;
    let old = first.bind().unwrap();
    let foreign = other.bind().unwrap();
    assert_eq!(first.irq.source(), other.irq.source());
    assert_eq!(old.generation, foreign.generation);
    assert_ne!(old, foreign);
    let sweep = first.revoke_control.revoke().unwrap();
    assert!(!other.irq.advance_revocation(&sweep, Slow).unwrap());
    assert_eq!(other.irq.inspect(foreign), Ok(Phase::Bound));
    assert!(first.irq.advance_revocation(&sweep, Slow).unwrap());
    first.irq.retire_unprogrammed(old, Slow).unwrap();
    assert_eq!(first.edges.capacity().unwrap().free, free);
    other
        .irq
        .unbind((other.cage(), other.control), foreign, Slow)
        .unwrap();
    other.irq.retire_unprogrammed(foreign, Slow).unwrap();
    assert_eq!(first.irq.forget_retired(foreign), Err(Error::Stale));
    assert_eq!(other.irq.forget_retired(old), Err(Error::Stale));
    first.irq.forget_retired(old).unwrap();
    other.irq.forget_retired(foreign).unwrap();
}

#[test]
fn last_irq_position_retires_without_reissuing_or_charging_the_two_edges() {
    local::supply::<32>();
    let f = Fixture::new(1);
    let free = f.edges.capacity().unwrap().free;
    let before = core::num::NonZeroU64::new(u64::from(u32::MAX - 1)).unwrap();
    f.irq
        .state
        .acquire(|p| p.generation = Some(Generation::try_from(before).unwrap()))
        .unwrap();
    let last = f.bind().unwrap();
    assert_eq!(last.generation, Generation::LAST);
    assert_eq!(f.edges.capacity().unwrap().free, free - 2);
    f.irq.unbind((f.cage(), f.control), last, Slow).unwrap();
    f.irq.retire_unprogrammed(last, Slow).unwrap();
    assert_eq!(f.bind(), Err(Error::Exhausted));
    f.irq.forget_retired(last).unwrap();
    assert_eq!(f.bind(), Err(Error::Exhausted));
    assert_eq!(f.edges.capacity().unwrap().free, free);
    assert_eq!(f.irq.inspect(last), Err(Error::Stale));
}

#[test]
fn two_configurators_compete_then_retire_and_rebind() {
    local::supply::<32>();
    let f = Fixture::new(1);
    let peer = resident(CageStorage::new()).create().unwrap();
    let receive = peer.reserve().unwrap();
    let (alias, _) = role::deliver(
        f.irq.control(),
        Source::class(),
        (f.cage(), f.control),
        &peer,
        receive,
        role::Action::Share,
        Slow,
    )
    .unwrap();
    peer.receipts().forget(receive).unwrap();
    let free = f.edges.capacity().unwrap().free;
    let holdings = || {
        f.root
            .with_borrow(Slow, |p| p.observe().unwrap().holdings)
            .unwrap()
    };
    let original = holdings();
    let barrier = Barrier::new(2);
    let left = || (f.cage(), f.control);
    let right = || (CageSource::from_owner(&peer), alias);
    let bind = |control| {
        local::supply::<32>();
        barrier.wait();
        f.irq.bind(control, f.tick, f.root, Slow)
    };
    let (a, b) = thread::scope(|scope| {
        let first = scope.spawn(|| bind(left()));
        let second = scope.spawn(|| bind(right()));
        (first.join().unwrap(), second.join().unwrap())
    });

    // Planning can report a busy shared ancestor before the other
    // configurator runs to completion. Check both initial effects, then
    // retry each such refusal exactly once after both Turns have exited.
    let committed = usize::from(a.is_ok()) + usize::from(b.is_ok());
    assert!(committed <= 1);
    assert_eq!(f.edges.capacity().unwrap().free, free - 2 * committed);
    assert_eq!(holdings(), original + committed);
    let settle = |control, result| {
        use crate::utils::sync::treaty::TurnAcquireError::Busy;
        match result {
            Err(
                Error::Acquire(Busy)
                | Error::Source(
                    SourceError::Acquire(Busy) | SourceError::Pend(pend::Error::Acquire(Busy)),
                ),
            ) => f.irq.bind(control, f.tick, f.root, Slow),
            result => result,
        }
    };
    let (a, b) = (settle(left(), a), settle(right(), b));
    let id = match (a, b) {
        (Ok(id), Err(Error::Occupied)) | (Err(Error::Occupied), Ok(id)) => id,
        other => panic!("unexpected bind results {other:?}"),
    };
    assert_eq!(f.edges.capacity().unwrap().free, free - 2);
    assert_eq!(holdings(), original + 1);
    let control = (CageSource::from_owner(&peer), alias);
    f.irq.unbind(control, id, Slow).unwrap();
    f.irq.unbind(control, id, Slow).unwrap();
    assert_eq!(holdings(), original);
    assert_eq!(f.edges.capacity().unwrap().free, free - 2);
    assert_eq!(f.bind(), Err(Error::Occupied));
    assert_eq!(f.irq.notify(id, Slow), Err(Error::Shutting));
    assert_eq!(f.irq.finalize(id, Slow), Err(Error::Pending));
    assert_eq!(f.irq.inspect(id), Ok(Phase::Shutting));
    f.irq.retire_unprogrammed(id, Slow).unwrap();
    assert_eq!(f.edges.capacity().unwrap().free, free);
    let next = f.bind().unwrap();
    assert_ne!(id, next);
    assert_eq!(f.irq.unbind(control, id, Slow), Err(Error::Stale));
    assert_eq!(f.irq.notify(id, Slow), Err(Error::Stale));
    assert_eq!(f.irq.retire_unprogrammed(id, Slow), Err(Error::Stale));
    f.irq.notify(next, Slow).unwrap();
    assert!(f.lower());
}

#[test]
fn a_manager_can_close_a_revoked_child_before_discovery_without_reviving_it() {
    local::supply::<32>();
    let f = Fixture::new(1);
    let receive = f.owner.reserve().unwrap();
    let manager = (f.cage(), f.control);
    let (child, revoker) = role::deliver(
        f.irq.control(),
        Source::class(),
        manager,
        &f.owner,
        receive,
        role::Action::Derive {
            limit: Limit::new(Source::class(), 0).unwrap(),
            records: f.roles,
        },
        Slow,
    )
    .unwrap();
    f.owner.receipts().forget(receive).unwrap();
    let id = f.irq.bind((f.cage(), child), f.tick, f.root, Slow).unwrap();
    let sweep = revoker.unwrap().revoke().unwrap();
    assert_eq!(
        f.irq.notify(id, Slow),
        Err(Error::Source(SourceError::Pend(pend::Error::Revoked)))
    );
    assert!(f.irq.unbind((f.cage(), child), id, Slow).is_err());
    f.irq.unbind(manager, id, Slow).unwrap();
    assert!(f.irq.advance_revocation(&sweep, Slow).unwrap());
    assert_eq!(f.irq.inspect(id), Ok(Phase::Shutting));
    f.irq.retire_unprogrammed(id, Slow).unwrap();
    let next = f.bind().unwrap();
    assert!(!f.irq.advance_revocation(&sweep, Slow).unwrap());
    f.irq.notify(next, Slow).unwrap();
    assert!(f.lower());
}

#[path = "programming.rs"]
mod programming;
