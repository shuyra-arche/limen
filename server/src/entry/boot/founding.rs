//! Found the initial execution service using the image’s prepaid records.
use super::{seal::Seal, startup::Startup};
use crate::units::{
    dispatch::Dispatch,
    request::{Grant, first_kernel},
};
use core::mem::MaybeUninit;
use limen_treaty::start;
use {
    crate::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectSlot},
            nest::DeckPermit,
            pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply},
            room::{Admissions, Occupancy, Participants, Room},
            unit::{PublishedUnit, Stacks, UnitCustody, UnitPermit, UnitRecord, UnitRights},
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, UnitPool},
            custody::internal::Binding,
            founding::{create_first_user_local, create_with_context_permit},
            holding::unit::transfer_permit_to_cage,
        },
        utils::sync::treaty::TurnMode::Fast,
    },
    metal::processor::treaty::{DispatchSet, Dispatchers, Major, Terminal, user::Image},
};

const PAGE: usize = 4096;

pub struct Supply<const S: usize, const A: usize, const P: usize, const D: usize> {
    pub routes: &'static PendPool<Grant>,
    pub units: &'static PendPool<UnitPermit>,
    pub stacks: &'static mut Stacks<S>,
    pub records: &'static mut [UnitRecord<KernelBinding>],
    pub admissions: &'static mut Admissions<A>,
    pub participants: &'static mut Participants<P>,
    pub dispatchers: &'static mut Dispatchers<Occupancy, D>,
    pub launches: &'static mut [super::Launch],
}

pub struct Payload {
    pub image: Image,
    pub work: fn(&mut Current) -> u64,
    pub clock_domain: u64,
    pub manifest: &'static [u8],
}

/// The only caller owns the original Major and the unique installation.
/// All records are initialized before either dispatcher is released.
#[inline(never)]
pub(super) fn found<const S: usize, const A: usize, const P: usize, const D: usize>(
    seal: &mut Seal,
    major: Major,
    binding: Binding,
    grant: HoldingAccess<DeckPermit>,
    terminal: Terminal,
    payload: Payload,
    funding: Supply<S, A, P, D>,
    arguments: &mut [u8],
) -> (Startup, Dispatch, &'static mut [super::Launch]) {
    let Payload {
        image,
        work: work_entry,
        clock_domain,
        manifest,
    } = payload;
    static mut POOL: MaybeUninit<UnitPool> = MaybeUninit::uninit();
    static mut ROOM: MaybeUninit<Room> = MaybeUninit::uninit();
    static mut SET: MaybeUninit<DispatchSet<Occupancy>> = MaybeUninit::uninit();
    static K_CAGE: CageStorage = CageStorage::new();
    static U_CAGE: CageStorage = CageStorage::new();
    static WORK_CAGE: CageStorage = CageStorage::new();
    static UNIT_CAGE: CageStorage = CageStorage::new();
    static ROUTE_CAGE: CageStorage = CageStorage::new();
    static SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static FIRST_SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static FIRST_USER: ObjectSlot<UnitCustody> = ObjectSlot::new();
    static WORK: ObjectSlot<UnitCustody> = ObjectSlot::new();

    let stacks = funding.stacks;
    let dispatchers = funding.dispatchers;
    let records = funding.records;
    let admissions = funding.admissions;
    let participants = funding.participants;
    let (major, stacks, records, admissions, participants, dispatchers) = native_fixture!(@inspect super::observer::unqualified,
        (major, stacks, records, admissions, participants, dispatchers)
    );
    for (index, launch) in funding.launches.iter().enumerate() {
        assert!(dispatchers.supply_minor(index + 1, launch.minor));
    }
    let (units, room, set) = seal
        .establish(
            major,
            binding,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
        )
        .map_err(|failure| failure.reason)
        .unwrap();
    let units = unsafe { (&mut *(&raw mut POOL)).write(units) };
    let room = unsafe { (&mut *(&raw mut ROOM)).write(room) };
    let dispatchers = unsafe { (&mut *(&raw mut SET)).write(set) };
    let kernel_cage = K_CAGE.create().unwrap();
    let user_cage = U_CAGE.create().unwrap();
    let work_cage = WORK_CAGE.create().unwrap();
    let unit_issuer = UNIT_CAGE.create().unwrap();
    let route_issuer = ROUTE_CAGE.create().unwrap();
    let kernel = unsafe {
        create_with_context_permit(
            units,
            first_kernel,
            binding,
            grant,
            Some(kernel_cage.reference()),
        )
    }
    .unwrap();
    let work = unsafe {
        create_with_context_permit(
            units,
            work_entry,
            binding,
            grant,
            Some(work_cage.reference()),
        )
    }
    .unwrap();
    static mut POSITION: crate::basis::unit::FirstAdmission =
        crate::basis::unit::FirstAdmission::new();
    let (user, position) = unsafe {
        create_first_user_local(
            units,
            crate::entry::hook::user(image),
            binding,
            grant,
            user_cage.reference(),
            &mut *(&raw mut POSITION),
        )
    }
    .map_err(|failure| failure.0)
    .unwrap();
    native_fixture!(@observe { assert!(admission::submit(units, room, user).is_err());assert!(position.decision().is_none()); });
    let kernel_admission = admission::submit(units, room, kernel).unwrap();
    let work_object = units
        .publish_in(work, unit_issuer.directory(), &WORK, Fast)
        .unwrap();
    let first_user = units
        .publish_in(user, unit_issuer.directory(), &FIRST_USER, Fast)
        .unwrap();
    let (submit_work, _) = work_object
        .issue_permit(
            units,
            UnitRights::SUBMIT,
            RootSupply::new(funding.units, &SUBMIT),
            Fast,
        )
        .unwrap();
    let (submit_user, _) = first_user
        .issue_permit(
            units,
            UnitRights::SUBMIT,
            RootSupply::new(funding.units, &FIRST_SUBMIT),
            Fast,
        )
        .unwrap();
    let consent = user_cage.reserve().unwrap();
    let work_handle =
        transfer_permit_to_cage(units, submit_work, &user_cage, consent, Fast).unwrap();
    user_cage.receipts().forget(consent).unwrap();
    let work_handle = user_cage.expose_handle(work_handle).unwrap().word();

    let (dispatch, service, description) = unsafe {
        Dispatch::establish(
            units,
            room,
            dispatchers,
            terminal,
            &route_issuer,
            funding.routes,
            user,
            &user_cage,
        )
    };
    write_start(
        arguments,
        image,
        work_handle,
        description,
        clock_domain,
        manifest,
    );
    // Publication transfers management to the issuing directory. Keep
    // its disposition handles and Cage ownership after the stack switch.
    static mut OWNERS: MaybeUninit<([CageOwner; 5], PublishedUnit, PublishedUnit)> =
        MaybeUninit::uninit();
    let _owners = unsafe {
        (&mut *(&raw mut OWNERS)).write((
            [kernel_cage, user_cage, work_cage, unit_issuer, route_issuer],
            work_object,
            first_user,
        ))
    };
    let startup = Startup {
        units,
        room,
        dispatchers,
        binding,
        kernel: (kernel, kernel_admission),
        user,
        submit: submit_user,
        position,
        service,
    };
    native_fixture!(@observe {
        super::observer::inspect(startup, dispatch, grant, work, &_owners.1, &_owners.2);
    });
    (startup, dispatch, funding.launches)
}

fn write_start(
    bytes: &mut [u8],
    image: Image,
    work: u64,
    route: start::RouteDescription,
    clock_domain: u64,
    manifest: &[u8],
) {
    assert!(bytes.len().is_multiple_of(PAGE));
    assert!(bytes.len() >= PAGE && manifest.len() <= bytes.len() - PAGE);
    assert_eq!(image.readonly.0, image.arguments);
    assert_eq!(
        image.arguments.checked_add(bytes.len()),
        Some(image.readonly.1)
    );
    bytes.fill(0);
    bytes[PAGE..PAGE + manifest.len()].copy_from_slice(manifest);
    let mut application = [0; 16];
    application[..8].copy_from_slice(&(image.arguments as u64 + PAGE as u64).to_le_bytes());
    application[8..].copy_from_slice(&(manifest.len() as u64).to_le_bytes());
    let descriptor = start::Description {
        clock_domain,
        handles: &[work],
        routes: &[route],
        arguments: &application,
    };
    let mut handles = [0; 3];
    let mut identities = [[0; 2]; 1];
    let workspace = start::Workspace {
        handles: &mut handles,
        identities: &mut identities,
    };
    let len = descriptor.write(&mut bytes[16..PAGE], workspace).unwrap();

    bytes[..8].copy_from_slice(&((image.arguments + 16) as u64).to_le_bytes());
    bytes[8..16].copy_from_slice(&(len as u64).to_le_bytes());
}
