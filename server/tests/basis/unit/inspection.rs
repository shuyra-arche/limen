//! Independent result quotas survive branch collection and Unit reuse.

use core::mem::MaybeUninit;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding, UnitPool};
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::founding::{
    self as creation, CreateInput, CreateSlot, CreateStatus, Creation, KernelStart,
};
use limen_server::cross::participation::establishment;

#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../pend/material.rs"]
mod pend_material;
#[path = "derived.rs"]
mod unit_derived;
#[path = "founding.rs"]
mod unit_founding;
#[path = "material.rs"]
mod unit_material;
#[path = "roots.rs"]
mod unit_roots;
#[cfg(target_os = "uefi")]
#[path = "../../entry/boot/material/window.rs"]
mod window;

#[cfg(target_os = "uefi")]
static WINDOW: window::Window<4> = window::Window::new();

#[cfg(target_os = "uefi")]
pub(crate) fn prepare_uefi() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

use {
    limen_server::{
        self,
        basis::{
            cage::{CageStorage, CloseProgress, ObjectRoots, ObjectSlot},
            pend::{HoldingSlot, RootSupply},
            room::{Admissions, Occupancy, Participants, Room},
            unit::{
                End, Error, InspectionStorage, KernelProfile, Origin, PermitError, Stacks, UnitId,
                UnitPermit, UnitRecord, UnitRights,
                founding::{UnitGrant, UnitIssues, UnitReceivers},
            },
        },
        entry::boot::Boot,
        utils::sync::treaty::TurnMode::Slow,
    },
    metal::processor::treaty::{Dispatchers, ProcessorId},
};

use metal::model::ByteLength;

static mut STACKS: Stacks<2> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; 2] = [const { Stack::new() }; 2];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut LARGE: InspectionStorage<6> = InspectionStorage::new();
static mut SMALL: InspectionStorage<1> = InspectionStorage::new();
static mut EMPTY: InspectionStorage<0> = InspectionStorage::new();
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut UNITS: MaybeUninit<UnitPool> = MaybeUninit::uninit();
static DIRECT: [HoldingSlot<UnitPermit>; 8] = [const { HoldingSlot::new() }; 8];
static RECEIVER: CageStorage = CageStorage::new();
static OBJECT: limen_server::basis::cage::ObjectSlot<limen_server::basis::unit::UnitCustody> =
    limen_server::basis::cage::ObjectSlot::new();
static SLOT: CreateSlot = CreateSlot::new();
static ENTRY: KernelStart = KernelStart::new(never_entered);

fn never_entered(_: &mut Current) -> u64 {
    panic!("dormant inspection Unit entered");
}

fn finish(units: &UnitPool, room: &Room, unit: UnitId) {
    ending::stop_dormant(units, room, unit).unwrap();
    ending::finish_end(units, room, unit).unwrap();
}

pub fn check(mut boot: Boot<'_>) {
    #[cfg(target_arch = "riscv64")]
    let scope = memory::extent(0x8440_0000, 0x8440_4000);
    #[cfg(target_os = "uefi")]
    let scope = WINDOW.inspect(&boot);
    // This guest owns this checked, disjoint physical extent for its supplies.
    let split = scope.start().advance(ByteLength::new(2 * 4096)).unwrap();
    let (unit, edges) = scope.split(split).unwrap();
    unsafe {
        let edges = pend_material::prepare(&boot, edges);
        unit_material::prepare(&boot, unit, edges);
    }
    let processor = ProcessorId::new(boot.processor());
    let records = unsafe { &mut *(&raw mut RECORDS) };
    assert!(
        records[0]
            .supply_inspection(unsafe { &mut *(&raw mut EMPTY) })
            .is_err()
    );
    assert!(
        records[0]
            .supply_inspection(unsafe { &mut *(&raw mut LARGE) })
            .is_ok()
    );
    let small = unsafe { &mut *(&raw mut SMALL) };
    // A record cannot silently replace capacity it already owns.
    let small = records[0].supply_inspection(small).unwrap_err();
    assert!(records[1].supply_inspection(small).is_ok());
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
    let units = unsafe { (&mut *(&raw mut UNITS)).write(units) };
    let first = unsafe { limen_server::cross::founding::create(units, never_entered) }.unwrap();
    branches(units, &room, first);
    let replacement =
        unsafe { limen_server::cross::founding::create(units, never_entered) }.unwrap();
    assert_ne!(replacement, first);
    // Keep the first record occupied without retaining the branch exercise's
    // stack frame across an independent creation transaction.
    initial_quota(units, &room, processor);
    // Reusing the result record keeps its supplied quota and its free list.
    static HOME: CageStorage = CageStorage::new();
    static mut INDEX: ObjectRoots<6> = ObjectRoots::new();
    static mut OBJECT: core::mem::MaybeUninit<ObjectSlot<limen_server::basis::unit::UnitCustody>> =
        core::mem::MaybeUninit::uninit();
    let home = HOME.create().unwrap();
    let slot =
        unsafe { (&mut *(&raw mut OBJECT)).write(ObjectSlot::with_roots(&mut *(&raw mut INDEX))) };
    let object = units
        .publish_in(replacement, home.directory(), slot, Slow)
        .unwrap();
    let mut grants = [const { None }; 6];
    for (index, slot) in grants.iter_mut().enumerate() {
        *slot = Some(
            object
                .issue_permit(
                    units,
                    UnitRights::INSPECT,
                    RootSupply::new(unit_material::supply(), &DIRECT[index]),
                    Slow,
                )
                .unwrap(),
        );
    }
    finish(units, &room, replacement);
    for grant in grants {
        let (holding, revoker) = grant.unwrap();
        holding.release().unwrap();
        unit_roots::discover(&object, unit_material::supply(), revoker.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    assert_eq!(object.reap(units, Slow), Ok(End::Cancelled));
    unit_material::finish();
    pend_material::finish();
}

fn branches(units: &'static UnitPool, room: &Room, unit: UnitId) {
    static HOME: guest::execution::UnitHome = guest::execution::UnitHome::new();
    let (_home, object) = HOME.publish(units, unit);
    let (root, revoker) = object
        .issue_permit(
            units,
            UnitRights::INSPECT,
            RootSupply::new(unit_material::supply(), &DIRECT[0]),
            Slow,
        )
        .unwrap();
    let mut children = [const { None }; 5];
    for (index, child) in children.iter_mut().take(4).enumerate() {
        *child = Some(
            units
                .derive_permit(
                    root,
                    unit_material::supply(),
                    &DIRECT[index + 1],
                    UnitRights::INSPECT,
                    Slow,
                )
                .unwrap(),
        );
    }
    // A Pend branch independently limits its direct children to four. A
    // grandchild still consumes a sixth position in the Unit's own quota.
    children[4] = Some(
        units
            .derive_permit(
                children[0].as_ref().unwrap().0,
                unit_material::supply(),
                &DIRECT[5],
                UnitRights::INSPECT,
                Slow,
            )
            .unwrap(),
    );
    assert!(matches!(
        units.derive_permit(
            root,
            unit_material::supply(),
            &DIRECT[6],
            UnitRights::INSPECT,
            Slow
        ),
        Err(PermitError::Unit(Error::Capacity))
    ));
    let (released, branch) = children[1].take().unwrap();
    released.release().unwrap();
    unit_derived::discover(unit_material::supply(), branch.pend_id())
        .reclaim(Slow)
        .unwrap();
    units.collect_inspect(unit).unwrap();
    children[1] = Some(
        units
            .derive_permit(
                root,
                unit_material::supply(),
                &DIRECT[2],
                UnitRights::INSPECT,
                Slow,
            )
            .unwrap(),
    );
    // Non-retaining rights consume no INSPECT position, even at full quota.
    let (control, control_branch) = object
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(unit_material::supply(), &DIRECT[7]),
            Slow,
        )
        .unwrap();
    finish(units, room, unit);
    assert_eq!(object.reap(units, Slow), Err(Error::Inspected));

    // Ancestor revocation releases result retention before holders release.
    revoker.revoke().unwrap();
    assert_eq!(object.reap(units, Slow), Ok(End::Cancelled));
    for child in children.into_iter().rev() {
        let (holding, branch) = child.unwrap();
        holding.release().unwrap();
        unit_derived::discover(unit_material::supply(), branch.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
    root.release().unwrap();
    unit_roots::discover(&object, unit_material::supply(), revoker.pend_id())
        .reclaim(Slow)
        .unwrap();
    control.release().unwrap();
    unit_roots::discover(&object, unit_material::supply(), control_branch.pend_id())
        .reclaim(Slow)
        .unwrap();
}

fn initial_quota(units: &'static UnitPool, room: &Room, processor: ProcessorId) {
    let owner = RECEIVER.create().unwrap();
    let receivers = [
        UnitReceivers::reserve(&owner, &[UnitRights::INSPECT]).unwrap(),
        UnitReceivers::reserve(&owner, &[UnitRights::INSPECT]).unwrap(),
    ];
    let supply = unit_material::supply();
    let grants = [
        UnitGrant::new(&owner, receivers[0], 0).unwrap(),
        UnitGrant::new(&owner, receivers[1], 0).unwrap(),
    ];
    let key = SLOT.key().unwrap();
    let request = CreateInput {
        units,
        entry: &ENTRY,
        processor,
        origin: Origin::default(),
        cage: Some(limen_server::basis::cage::CageTarget::Existing(
            owner.reference(),
        )),
        memory: None,
        issues: Some(UnitIssues::new(owner.directory(), &OBJECT, supply, grants).unwrap()),
        supervisor_permit: None,
    };
    assert!(matches!(
        unsafe { creation::prepare_unit(key, request) },
        Err(FoundingError::Capacity)
    ));
    assert!(matches!(key.recall(), Ok(CreateStatus::Vacant)));
    for receiver in receivers {
        assert!(
            owner
                .receipts()
                .initial_result(receiver.receipt())
                .unwrap()
                .is_none()
        );
    }
    // The rejected bundle retained no record, stack, grant or receiver. The
    // same request key and exact candidate can publish one fitting grant.
    let Creation::Prepared(prepared) = (unsafe {
        creation::prepare_unit(
            key,
            CreateInput {
                issues: Some(
                    UnitIssues::new(owner.directory(), &OBJECT, supply, [grants[0]]).unwrap(),
                ),
                ..request
            },
        )
    })
    .unwrap() else {
        panic!("unaccepted candidate was consumed");
    };
    let receipt = creation::publish_unit(prepared)
        .map_err(|(error, _)| error)
        .unwrap();
    assert!(
        owner
            .receipts()
            .initial_result(receivers[0].receipt())
            .unwrap()
            .is_some()
    );
    assert!(
        owner
            .receipts()
            .initial_result(receivers[1].receipt())
            .unwrap()
            .is_none()
    );
    // Owner-audience receipts need explicit settlement; closing the Cage
    // cannot infer that their caller has observed or abandoned the result.
    owner.receipts().forget(receivers[0].receipt()).unwrap();
    owner.receipts().cancel(receivers[1].receipt()).unwrap();
    owner.receipts().forget(receivers[1].receipt()).unwrap();
    key.acknowledge().unwrap();
    let object = SLOT.take_unit_object(key).unwrap().unwrap();
    static SECOND: ObjectSlot<limen_server::basis::unit::UnitCustody> = ObjectSlot::new();
    assert!(matches!(
        units.publish_in(receipt.unit, owner.directory(), &SECOND, Slow),
        Err(PermitError::Unit(Error::Custody))
    ));
    owner.begin_close().unwrap();
    for _ in 0..32 {
        assert_eq!(owner.advance_close(Slow).unwrap(), CloseProgress::Pending);
        if OBJECT.returned().unwrap().is_some() {
            break;
        }
    }
    assert_eq!(
        object.advance(Slow).unwrap(),
        limen_server::basis::cage::ObjectProgress::Detached
    );
    let returned = OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.reap(units), Err(Error::NotEnded));
    assert_eq!(
        units.lifecycle(receipt.unit),
        Ok(limen_server::basis::unit::Lifecycle::Living)
    );
    assert!(units.cage(receipt.unit).unwrap() == Some(owner.reference()));
    finish(units, room, receipt.unit);
    assert_eq!(custody.reap(units), Ok(End::Cancelled));
    for _ in 0..32 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            unit_founding::reclaim_roots(&returned, 1);
            returned.retire(Slow).unwrap();
            return;
        }
    }
    panic!("receiver retained an unexpected creation obligation");
}
