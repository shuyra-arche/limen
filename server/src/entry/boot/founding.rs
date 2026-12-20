//! Found the initial execution service using the image’s prepaid records.
use super::{seal::Seal, startup::Startup};
use crate::units::{dispatch::Dispatch, request::first_kernel};
use core::mem::MaybeUninit;
use limen_treaty::start;
use {
    crate::{
        basis::{
            cage::{CageOwner, CageStorage, ObjectSlot},
            mapping::DeckPermit,
            pend::{BranchRevoker, HoldingAccess, HoldingSlot, PendPool, RootSupply},
            room::{Admissions, Occupancy, Participants, Room},
            unit::{
                PublishedUnit, Stacks, UnitCustody, UnitId, UnitPermit, UnitRecord, UnitRights,
            },
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, UnitPool},
            custody::internal::Binding,
            founding::{create_first_user_local, create_with_deck_permit},
            holding::unit::transfer_permit_to_cage,
        },
        utils::sync::treaty::TurnMode::Fast,
    },
    metal::processor::treaty::{DispatchSet, Dispatchers, InitialEntry, Terminal, user::Image},
};

const PAGE: usize = 4096;

pub struct Supply<const S: usize, const A: usize, const P: usize, const D: usize> {
    pub stacks: &'static mut Stacks<S>,
    pub records: &'static mut [UnitRecord<KernelBinding>],
    pub admissions: &'static mut Admissions<A>,
    pub participants: &'static mut Participants<P>,
    pub dispatchers: &'static mut Dispatchers<Occupancy, D>,
    pub launches: &'static mut [super::Launch],
}

/// Material is owned by the individual Work Unit through its original
/// Cage and publication. Only Submit crosses into the first User Cage.
pub struct Work {
    entry: fn(&mut Current) -> u64,
    cage: CageStorage,
    position: ObjectSlot<UnitCustody>,
    submit: HoldingSlot<UnitPermit>,
    owner: MaybeUninit<(CageOwner, UnitId, PublishedUnit, BranchRevoker)>,
}

impl Work {
    pub const fn new(entry: fn(&mut Current) -> u64) -> Self {
        Self {
            entry,
            cage: CageStorage::new(),
            position: ObjectSlot::new(),
            submit: HoldingSlot::new(),
            owner: MaybeUninit::uninit(),
        }
    }

    fn install(
        &'static mut self,
        units: &'static UnitPool,
        binding: Binding,
        grant: HoldingAccess<DeckPermit>,
        issuer: &CageOwner,
        records: &'static PendPool<UnitPermit>,
        target: &CageOwner,
    ) -> u64 {
        let cage = self.cage.create().unwrap();
        let work = unsafe {
            create_with_deck_permit(units, self.entry, binding, grant, Some(cage.reference()))
        }
        .unwrap();
        let object = units
            .publish_in(work, issuer.directory(), &self.position, Fast)
            .unwrap();
        let (submit, revoker) = object
            .issue_permit(
                units,
                UnitRights::SUBMIT,
                RootSupply::new(records, &self.submit),
                Fast,
            )
            .unwrap();
        let consent = target.reserve().unwrap();
        let local = transfer_permit_to_cage(units, submit, target, consent, Fast).unwrap();
        target.receipts().forget(consent).unwrap();
        let word = target.expose_handle(local).unwrap().word();
        let _owner = self.owner.write((cage, work, object, revoker));
        native_fixture!(@observe { super::observer::record_work(work, &_owner.2); });
        word
    }
}

pub struct Payload {
    /// Local, single-consumer handoff of a completed Loader's product.
    pub loaded: crate::units::loader::Delivery,
    pub image: Image,
    pub work: &'static mut [Work],
    pub services: &'static mut [super::Service],
    pub endpoints: &'static mut [MaybeUninit<super::Endpoint>],
    /// One word per Work, followed by the startup words for each service.
    pub handles: &'static mut [u64],
    pub descriptions: &'static mut [MaybeUninit<start::RouteDescription>],
    pub workspace: start::Workspace<'static>,
    pub clock_domain: u64,
    pub manifest: &'static [u8],
}

/// The only caller holds the initial entry and the unique installation.
/// All records are initialized before either dispatcher is released.
#[inline(never)]
pub(super) fn found<const S: usize, const A: usize, const P: usize, const D: usize>(
    seal: &mut Seal,
    initial: InitialEntry,
    binding: Binding,
    grant: HoldingAccess<DeckPermit>,
    target: &mut super::KernelRoot,
    terminal: Terminal,
    payload: Payload,
    funding: Supply<S, A, P, D>,
    pools: super::direct::Pools,
    arguments: &mut [u8],
    waiting: &mut Option<&'static mut crate::units::loader::Loaded>,
) -> (Startup, Dispatch, &'static mut [super::Launch]) {
    let Payload {
        loaded,
        image,
        work,
        services,
        endpoints,
        handles,
        descriptions,
        workspace,
        clock_domain,
        manifest,
    } = payload;
    let jobs = work.len();
    let partners = services.iter().filter(|s| s.paired_user()).count();
    let count = jobs.checked_add(2 + partners).expect("initial Units");
    assert!(funding.records.len() >= count && S >= count && A >= 2);
    assert!(!services.is_empty() && services[0].handles() == 0);
    let extra = services.iter().map(super::Service::handles).sum::<usize>();
    assert_eq!(handles.len(), jobs + extra);
    assert_eq!(services.len(), descriptions.len());
    assert_eq!(services.len(), endpoints.len());
    let len = start::encoded_len(handles.len(), services.len(), 16).unwrap();
    assert!(
        workspace.handles.len() >= handles.len() + 2 * services.len()
            && workspace.identities.len() >= services.len()
    );
    assert!(
        handles.len() + 2 * services.len()
            <= CageStorage::handle_capacity(pools.extension.is_some())
    );
    // Each Work receives Submit. The first User has independent Submit
    // and Stop branches. Each service delivers a Route and its Receipt.
    assert!(pools.units.free_records().unwrap() >= count);
    assert!(pools.routes.free_records().unwrap() >= 2 * (services.len() + partners));
    if let Some(pool) = pools.extension {
        assert!(pool.capacity().unwrap().free > 0);
    }
    let offset = (16 + len).next_multiple_of(PAGE);
    assert!(clock_domain != 0 && arguments.len().is_multiple_of(PAGE));
    assert!(offset <= arguments.len() && manifest.len() <= arguments.len() - offset);
    assert_eq!(image.readonly.0, image.arguments);
    assert_eq!(
        image.arguments.checked_add(arguments.len()),
        Some(image.readonly.1)
    );
    static mut POOL: MaybeUninit<UnitPool> = MaybeUninit::uninit();
    static mut ROOM: MaybeUninit<Room> = MaybeUninit::uninit();
    static mut SET: MaybeUninit<DispatchSet<Occupancy>> = MaybeUninit::uninit();
    static K_CAGE: CageStorage = CageStorage::new();
    static U_CAGE: CageStorage = CageStorage::new();

    static UNIT_CAGE: CageStorage = CageStorage::new();
    static ROUTE_CAGE: CageStorage = CageStorage::new();

    static FIRST_SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static FIRST_USER: ObjectSlot<UnitCustody> = ObjectSlot::new();

    let stacks = funding.stacks;
    let dispatchers = funding.dispatchers;
    let records = funding.records;
    let admissions = funding.admissions;
    let participants = funding.participants;
    let (initial, stacks, records, admissions, participants, dispatchers) = native_fixture!(@inspect super::observer::unqualified,
        (initial, stacks, records, admissions, participants, dispatchers)
    );
    for (index, launch) in funding.launches.iter().enumerate() {
        assert!(dispatchers.supply_minor(index + 1, launch.record));
    }
    let (units, room, set) = seal
        .establish(
            initial,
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
    if let Some(pool) = pools.extension {
        user_cage.supply(pool, Fast).unwrap();
    }

    let unit_issuer = UNIT_CAGE.create().unwrap();
    let route_issuer = ROUTE_CAGE.create().unwrap();
    let kernel = unsafe {
        create_with_deck_permit(
            units,
            first_kernel,
            binding,
            grant,
            Some(kernel_cage.reference()),
        )
    }
    .unwrap();
    static mut POSITION: crate::basis::unit::FirstAdmission =
        crate::basis::unit::FirstAdmission::new();
    let user_binding = target.custody.execution_binding();
    assert_ne!(binding.deck().nest(), user_binding.deck().nest());
    let (user, position) = unsafe {
        target.custody.resume_local().expect("private User root");
        create_first_user_local(
            units,
            crate::entry::hook::user(image),
            user_binding,
            target.permit,
            user_cage.reference(),
            &mut *(&raw mut POSITION),
        )
    }
    .map_err(|failure| failure.0)
    .unwrap();
    unsafe { target.custody.pause_local() }.expect("return to permanent root");
    native_fixture!(@observe { assert!(admission::submit(units, room, user).is_err());assert!(position.decision().is_none()); });
    let kernel_admission = admission::submit(units, room, kernel).unwrap();
    for (job, handle) in work.iter_mut().zip(handles.iter_mut()) {
        *handle = job.install(units, binding, grant, &unit_issuer, pools.units, &user_cage);
    }
    let first_user = units
        .publish_in(user, unit_issuer.directory(), &FIRST_USER, Fast)
        .unwrap();
    static STOP: HoldingSlot<UnitPermit> = HoldingSlot::new();
    let stop = first_user
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(pools.units, &STOP),
            Fast,
        )
        .unwrap();
    let (submit_user, submit_close) = first_user
        .issue_permit(
            units,
            UnitRights::SUBMIT,
            RootSupply::new(pools.units, &FIRST_SUBMIT),
            Fast,
        )
        .unwrap();
    static mut OWNERS: MaybeUninit<(
        [CageOwner; 4],
        PublishedUnit,
        BranchRevoker,
        (HoldingAccess<UnitPermit>, BranchRevoker),
    )> = MaybeUninit::uninit();
    let owners = unsafe {
        (&mut *(&raw mut OWNERS)).write((
            [kernel_cage, user_cage, unit_issuer, route_issuer],
            first_user,
            submit_close,
            stop,
        ))
    };
    let (dispatch, service) = Dispatch::establish(
        loaded,
        pools.units,
        waiting,
        units,
        room,
        dispatchers,
        terminal,
        &owners.0[3],
        pools.routes,
        user,
        &owners.0[1],
        &mut handles[jobs..],
        services,
        endpoints,
        descriptions,
    );
    // Dispatch established one complete description per service.
    let descriptions = unsafe { descriptions.assume_init_ref() };
    write_start(
        arguments,
        image,
        handles,
        descriptions,
        clock_domain,
        manifest,
        workspace,
        offset,
    );
    let startup = Startup {
        user_binding,
        units,
        room,
        dispatchers,
        binding,
        kernel: (kernel, kernel_admission),
        user,
        submit: submit_user,
        stop: owners.3.0,
        position,
        service,
    };
    native_fixture!(@observe {
        super::observer::inspect(startup,dispatch,grant,&owners.1,pools.units,pools.routes);
    });
    (startup, dispatch, funding.launches)
}

fn write_start(
    bytes: &mut [u8],
    image: Image,
    work: &[u64],
    routes: &[start::RouteDescription],
    clock_domain: u64,
    manifest: &[u8],
    workspace: start::Workspace<'_>,
    offset: usize,
) {
    bytes.fill(0);
    bytes[offset..offset + manifest.len()].copy_from_slice(manifest);
    let mut application = [0; 16];
    application[..8].copy_from_slice(&(image.arguments as u64 + offset as u64).to_le_bytes());
    application[8..].copy_from_slice(&(manifest.len() as u64).to_le_bytes());
    let descriptor = start::Description {
        clock_domain,
        handles: work,
        routes,
        arguments: &application,
    };
    let len = descriptor.write(&mut bytes[16..offset], workspace).unwrap();

    bytes[..8].copy_from_slice(&((image.arguments + 16) as u64).to_le_bytes());
    bytes[8..16].copy_from_slice(&(len as u64).to_le_bytes());
}
