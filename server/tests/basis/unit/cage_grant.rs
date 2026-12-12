//! Delegated creation rechecks the original BIND path at publication.

use super::{dispatch, execution, finish};
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::founding::{
    self as creation, CreateInput, CreatePermits, CreateSlot, CreateStatus, Creation, KernelStart,
};
use limen_server::cross::occupancy::leave as occupancy_leave;
use {
    limen_server::{
        basis::{
            cage::{self, CageBind, CageLocator, CageStorage, CageTarget},
            pend::{HoldingAccess, HoldingSlot, RootSupply},
            unit::{End, Origin, UnitPermit, UnitRights},
        },
        utils::sync::treaty::{TurnLock, TurnMode::Fast},
    },
    metal::processor::treaty::ProcessorId,
};

static HOME: CageStorage = CageStorage::new();
static OBJECT: cage::ObjectSlot<cage::CageOwner> = cage::ObjectSlot::new();
static SPACE: CageStorage = CageStorage::new();
static SUPERVISOR: HoldingSlot<UnitPermit> = HoldingSlot::new();
static ROOTS: [HoldingSlot<CageBind>; 2] = [const { HoldingSlot::new() }; 2];
static GRANTS: [HoldingSlot<CageBind>; 2] = [const { HoldingSlot::new() }; 2];
static REQUEST: CreateSlot = CreateSlot::new();
static ENTRY: KernelStart = KernelStart::new(member);
static INPUT: TurnLock<Option<Inputs>> = TurnLock::new(None);

#[derive(Clone, Copy)]
struct Inputs {
    space: CageLocator,
    supervisor: HoldingAccess<UnitPermit>,
    grants: [HoldingAccess<CageBind>; 2],
}

fn creator(current: &mut Current) -> u64 {
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    let watermark = {
        let mark = core::hint::black_box(0u8);
        let range = super::unit_stack((&raw const mark).addr());
        // The creator exclusively owns its current stack through both
        // preparations and preserves the old bytes across each Yield.
        unsafe { super::stack::Watermark::paint(range) }
    };
    let input = INPUT.acquire(|input| input.unwrap()).unwrap();
    for grant in input.grants {
        let key = REQUEST.key().unwrap();
        let request = CreateInput {
            entry: &ENTRY,
            units: &execution().units,
            processor: ProcessorId::new(current.processor()),
            origin: Origin {
                creator: None,
                supervisor: Some(current.id()),
            },
            cage: Some(CageTarget::Existing(input.space)),
            memory: None,
            issues: None,
            supervisor_permit: None,
        };
        let permits = CreatePermits {
            supervisor: Some(input.supervisor),
            cage: Some(grant),
            context: None,
        };
        super::trace_stack("delegated Cage prepare entered");
        let outcome = unsafe { current.prepare_delegated_child(key, request, permits) }.unwrap();
        assert!(matches!(outcome, Creation::Prepared(_)));
        super::trace_stack("delegated Cage prepare returned");
        current.yield_now().unwrap();
    }
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    watermark.report("delegated-cage-creator");
    83
}

fn member(current: &mut Current) -> u64 {
    let original = INPUT.acquire(|input| input.unwrap().space).unwrap();
    assert!(current.cage().unwrap() == Some(original));
    assert_eq!(original.counts(), Ok((1, 0)));
    let source = current.cage_source().unwrap().unwrap();
    let receive = source.reserve_receive().unwrap();
    source.cancel_receive(receive).unwrap();
    source.forget_receive(receive).unwrap();
    84
}

pub(super) fn check() {
    let resident = execution();
    let units = &resident.units;
    let home = HOME.create().unwrap();
    let owner = home
        .directory()
        .publish_cage(&SPACE, &OBJECT, Fast)
        .unwrap();
    let space = owner.reference().unwrap();
    let supply = super::cage_material::supply();
    let roots = ROOTS.each_ref().map(|slot| {
        owner
            .issue_bind(RootSupply::new(supply, slot), Fast)
            .unwrap()
    });
    let grants = core::array::from_fn(|n| {
        space
            .derive_bind(roots[n].0, supply, &GRANTS[n], Fast)
            .unwrap()
            .0
    });
    let creator = unsafe { limen_server::cross::founding::create(units, creator) }.unwrap();
    static UNIT_HOME: UnitHome = UnitHome::new();
    let (_home, creator_object) = UNIT_HOME.publish(units, creator);
    let (supervisor, _) = creator_object
        .issue_permit(
            units,
            UnitRights::ADMIT_MEMBER,
            RootSupply::new(super::unit_material::supply(), &SUPERVISOR),
            Fast,
        )
        .unwrap();
    INPUT
        .acquire(|input| {
            *input = Some(Inputs {
                space,
                supervisor,
                grants,
            })
        })
        .unwrap();
    admission::submit(units, &resident.room, creator).unwrap();
    let yield_creator = || {
        let leave = dispatch(creator);
        occupancy_leave::vacate(units, &resident.room, &resident.dispatchers, leave).unwrap();
    };

    super::trace_stack("delegated Cage first dispatch");
    yield_creator();
    super::trace_stack("delegated Cage first leave settled");
    let key = REQUEST.key().unwrap();
    assert_eq!(space.counts(), Ok((0, 1)));
    roots[0].1.revoke().unwrap();
    let token = key.take_over().unwrap();
    let Err((error, token)) = creation::publish_unit(token) else {
        panic!("revoked ancestor bound a new member");
    };
    assert!(matches!(
        error,
        FoundingError::Cage(cage::Error::Pend(limen_server::basis::pend::Error::Revoked))
    ));
    assert!(matches!(key.recall(), Ok(CreateStatus::InProgress)));
    creation::cancel_unit(token)
        .map_err(|(error, _)| error)
        .unwrap();
    assert_eq!(space.counts(), Ok((0, 0)));
    assert_eq!(units.member(creator), Ok(None));
    key.acknowledge().unwrap();

    super::trace_stack("delegated Cage second dispatch");
    yield_creator();
    super::trace_stack("delegated Cage second leave settled");
    let key = REQUEST.key().unwrap();
    let token = key.take_over().unwrap();
    let published = creation::publish_unit(token)
        .map_err(|(error, _)| error)
        .unwrap();
    let child = published.unit;
    assert!(published.fresh_cage.is_none());
    roots[1].1.revoke().unwrap();
    assert_eq!(space.counts(), Ok((1, 0)));
    assert!(units.cage(child).unwrap() == Some(space));
    assert_eq!(units.member(creator), Ok(Some(child)));
    key.acknowledge().unwrap();
    finish(creator, dispatch(creator), 83);
    admission::submit(units, &resident.room, child).unwrap();
    finish(child, dispatch(child), 84);
    assert_eq!(space.counts(), Ok((0, 0)));
    assert_eq!(units.reap(child), Ok(End::Returned { value: 84 }));
    assert_eq!(
        creator_object.reap(units, Fast),
        Ok(End::Returned { value: 83 })
    );
    supervisor.release().unwrap();
    super::unit_roots::discover(
        &creator_object,
        super::unit_material::supply(),
        supervisor.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
    for grant in grants {
        grant.release().unwrap();
    }
    super::cage_material::reclaim_children(2);
    for (root, _) in roots {
        root.release().unwrap();
        super::cage_material::reclaim_root(&owner, root.pend_id(), Fast);
    }
    INPUT.acquire(|input| *input = None).unwrap();
    owner.revoke(Fast).unwrap();
    assert_eq!(owner.advance(Fast).unwrap(), cage::ObjectProgress::Detached);
    let returned = OBJECT.returned().unwrap().unwrap();
    let child = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    child.begin_close().unwrap();
    super::bound_cage::finish_close(&child);
    home.begin_close().unwrap();
    super::bound_cage::finish_close(&home);
}
