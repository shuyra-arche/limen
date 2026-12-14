//! Resident capacity, cursor ordering and teardown while direct members outlive a supervisor.

use guest::execution::UnitHome;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::participation::establishment;
use {
    limen_server::{
        basis::{
            pend::{HoldingSlot, RootSupply},
            room::{Admissions, Occupancy, Participants},
            unit::{
                End, Error, KernelProfile, MemberPage, MemberStorage, Stacks, UnitPermit,
                UnitRecord, UnitRights,
            },
        },
        cross::inspection::{Inspection, ObservedEnd},
        entry::boot::Boot,
        utils::sync::treaty::TurnMode::Slow,
    },
    metal::processor::treaty::Dispatchers,
};

#[path = "standalone.rs"]
mod unit_material;

#[cfg(target_os = "uefi")]
pub(crate) use unit_material::prepare_uefi;

static INSPECT: HoldingSlot<UnitPermit> = HoldingSlot::new();
static mut STACKS: Stacks<5> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; 5] = [const { Stack::new() }; 5];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 6] = [const { UnitRecord::EMPTY }; 6];
static mut MEMBERS: MemberStorage<3> = MemberStorage::new();
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};

fn never_entered(_: &mut Current) -> u64 {
    panic!("dormant test Unit entered");
}

pub fn check(mut boot: Boot<'_>) {
    unit_material::prepare(&boot);
    let records = unsafe { &mut *(&raw mut RECORDS) };
    assert!(
        records[0]
            .supply_members(unsafe { &mut *(&raw mut MEMBERS) })
            .is_ok()
    );
    let (units, room, _) = establishment::establish_with_stacks(
        boot.take_major().unwrap(),
        KernelProfile::Direct,
        unsafe { &mut *(&raw mut STACKS) },
        records,
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let parent = unsafe { limen_server::cross::founding::create(&units, never_entered) }.unwrap();
    static UNIT_HOME: UnitHome = UnitHome::new();
    let (_home, parent_object) = UNIT_HOME.publish(&units, parent);
    let (inspect, _) = parent_object
        .issue_permit(
            &units,
            UnitRights::INSPECT,
            RootSupply::new(unit_material::supply(), &INSPECT),
            Slow,
        )
        .unwrap();
    let child = || unsafe {
        limen_server::cross::founding::create_supervised(&units, never_entered, parent)
    };
    let first = child().unwrap();
    let second = child().unwrap();
    let third = child().unwrap();
    assert_eq!(child(), Err(FoundingError::Capacity));
    let outsider = unsafe { limen_server::cross::founding::create(&units, never_entered) }.unwrap();
    assert_eq!(units.members(parent, None, &mut []), Err(Error::PageSize));
    assert_eq!(
        units.members(parent, None, &mut [None; 33]),
        Err(Error::PageSize)
    );

    let mut page = [None; 2];
    assert_eq!(
        units.members(parent, None, &mut page),
        Ok(MemberPage {
            count: 2,
            has_more: true
        })
    );
    assert_eq!(page, [Some(first), Some(second)]);
    let finish = |id| {
        ending::stop_dormant(&units, &room, id).unwrap();
        ending::finish_end(&units, &room, id).unwrap();
    };
    finish(second);
    assert_eq!(units.reap(second), Ok(End::Cancelled));
    // The removed cursor is a value. Its successor can include a new
    // generation in the original slot, and never includes the outsider.
    let replacement = child().unwrap();
    assert_ne!(replacement, second);
    assert_eq!(
        units.members(parent, Some(second), &mut page),
        Ok(MemberPage {
            count: 2,
            has_more: false
        })
    );
    assert_eq!(page, [Some(replacement), Some(third)]);
    assert_eq!(
        units.members(parent, Some(outsider), &mut page),
        Ok(MemberPage {
            count: 0,
            has_more: false
        })
    );
    assert_eq!(page, [None; 2]);
    finish(parent);
    assert_eq!(
        parent_object.reap(&units, Slow),
        Err(Error::MembersRemaining)
    );
    assert_eq!(child(), Err(FoundingError::UnitNotLive));
    // Every other stack still belongs to a live Unit. Only the original
    // supervisor stack can run this successor, despite its retained End.
    let stack_successor =
        unsafe { limen_server::cross::founding::create(&units, never_entered) }.unwrap();
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(&units, inspect, Slow),
        Ok(Inspection::Ended(ObservedEnd::Stopped))
    );
    for unit in [first, third, replacement, outsider, stack_successor] {
        finish(unit);
        assert_eq!(units.reap(unit), Ok(End::Cancelled));
    }
    assert_eq!(units.drained(parent), Ok(true));
    assert_eq!(parent_object.reap(&units, Slow), Err(Error::Inspected));
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(&units, inspect, Slow),
        Ok(Inspection::Ended(ObservedEnd::Stopped))
    );
    inspect.release().unwrap();
    assert_eq!(parent_object.reap(&units, Slow), Ok(End::Cancelled));
    unit_material::roots::discover(&parent_object, unit_material::supply(), inspect.pend_id())
        .reclaim(Slow)
        .unwrap();
    let successor =
        unsafe { limen_server::cross::founding::create(&units, never_entered) }.unwrap();
    assert_ne!(successor, parent);
    assert_eq!(units.members(parent, None, &mut page), Err(Error::Gone));
    assert_eq!(
        units.members(successor, None, &mut page),
        Ok(MemberPage {
            count: 0,
            has_more: false
        })
    );
    finish(successor);
    assert_eq!(units.reap(successor), Ok(End::Cancelled));
    unit_material::finish();
}
