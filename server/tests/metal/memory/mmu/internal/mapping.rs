//! Common ordinary RAM Memo lifecycle through a real installed local Nest.
#[path = "../../../../basis/ordinary_ram/authority.rs"]
mod cell_authority;
#[path = "../../../../basis/mapping/deck_authority.rs"]
pub(crate) mod deck_authority;
#[path = "../../../../basis/hold/native_authority.rs"]
mod flat_authority;
#[path = "../../../../basis/hold/native_destination.rs"]
mod flat_home;
#[path = "../../../../basis/mapping/reserve_authority.rs"]
pub(crate) mod reserve_authority;
use limen_server::cross::custody::internal::Custody;

use core::mem::MaybeUninit;
use limen_server::cross::holding::{CageSource, SourceError};
use metal::memory::mmu::internal::read_private;
use metal::memory::mmu::table::{TableId, TableProgress};

use limen_server::cross::{
    maintenance::{
        Error as MaintenanceError, begin_flat_maintenance, prepare_flat_maintenance,
        share_maintenance_to_cage,
    },
    span::{
        Error as DeliveryError, ReserveDelivery, share_reserve_to_cage, transfer_reserve_to_cage,
    },
};
use {
    limen_server::{
        basis::{
            cage::{
                self, CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published,
            },
            care::{
                CareCopy, CareOutcome, CareReceipt, CareReceiver, CareRequest, CareRequestId,
                CareRequestState, CareResult, CareSlice, CareZero,
            },
            cell::CellId,
            hold::{
                self, Flat, FlatDelete, FlatIssuer, FlatPermit, FlatRetirement, FlatRight,
                FlatStorage, HeldAt, Phase as FlatPhase, SlotOperation, SlotRequest, SlotRequestId,
                SlotResult, SlotStorage,
            },
            mapping::{self, NestReserve, RevocationProgress, ViewId, ViewPhase, ViewProgress},
            material::{
                self, CareId, CareMode, CarePhase, CellObject, CellPermit, CellReturn, CellStorage,
                Rights, grip,
                table::{CellPage, TableError},
            },
            pend::{self, HoldingAccess, HoldingSlot, PendPool, RootSupply, initial::InitialSpend},
        },
        utils::{
            allocator::treaty::{AllocationConstruction, AllocationId, Allowance},
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{
        ByteLength, ByteOffset, ByteRange, InternalAddress, InternalRange, PageCount, PageSize,
        PhysicalAddress, PhysicalRange,
    },
};

use metal::memory::mmu::internal::OwnedTable;

type TableStore = OwnedTable<CellPage>;

static DATA_SPENDING: InitialSpend = InitialSpend::for_cells();
static DATA_ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static CLOSING_SPENDING: InitialSpend = InitialSpend::for_cells();
static CLOSING_ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static DATA_HOME: CageStorage = CageStorage::new();
static DATA_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static DATA_RETURN: CellReturn = CellReturn::new();
static DATA_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static DATA_EFFECT: HoldingSlot<CellPermit> = HoldingSlot::new();
static TRANSLATION_HOME: CageStorage = CageStorage::new();
static TRANSLATION_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static TRANSLATION_RETURN: CellReturn = CellReturn::new();
static TRANSLATION_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static TRANSLATION_OTHER: HoldingSlot<CellPermit> = HoldingSlot::new();
static TRANSLATION_LATE: HoldingSlot<CellPermit> = HoldingSlot::new();
static STAGING_SPENDING: InitialSpend = InitialSpend::for_cells();
static STAGING_ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static REISSUE_SPENDING: InitialSpend = InitialSpend::for_cells();
static REISSUE_ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static STAGING_HOME: CageStorage = CageStorage::new();
static STAGING_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static STAGING_RETURN: CellReturn = CellReturn::new();
static STAGING_EFFECT: HoldingSlot<CellPermit> = HoldingSlot::new();
static mut STAGING_ACCESSES: grip::Pool<1> = grip::Pool::new();
static mut STAGING_CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
static mut DATA_ACCESSES: grip::Pool<2> = grip::Pool::new();
static mut DATA_CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
static FIRST_ACCESS: grip::Palm = grip::Palm::new();
static SECOND_ACCESS: grip::Palm = grip::Palm::new();
static mut LEFT_SLOTS: SlotStorage<2> = SlotStorage::new();
static mut RIGHT_SLOTS: SlotStorage<1> = SlotStorage::new();
static mut LEFT_FLAT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
static mut RIGHT_FLAT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
static LEFT_RETIREMENT: FlatRetirement = FlatRetirement::new();
static RIGHT_RETIREMENT: FlatRetirement = FlatRetirement::new();
static REISSUE_RETIREMENT: FlatRetirement = FlatRetirement::new();
static WRONG_RETURN: CellReturn = CellReturn::new();
static LEFT_HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
static LEFT_TRANSFER: HoldingSlot<FlatPermit> = HoldingSlot::new();
static LEFT_RELEASE: HoldingSlot<FlatPermit> = HoldingSlot::new();
static RIGHT_HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
static RIGHT_TRANSFER: HoldingSlot<FlatPermit> = HoldingSlot::new();
static REISSUE_HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
static REISSUE_TRANSFER: HoldingSlot<FlatPermit> = HoldingSlot::new();
static REISSUE_RELEASE: HoldingSlot<FlatPermit> = HoldingSlot::new();
static SLOT_REQUEST: SlotRequest = SlotRequest::new();
static TRANSFER_REPLAY: SlotRequest = SlotRequest::new();
static DATA_CONTROL: HoldingSlot<FlatPermit> = HoldingSlot::new();
static DATA_SUCCESSOR: HoldingSlot<FlatPermit> = HoldingSlot::new();
static CONTROL_PATH: [HoldingSlot<FlatPermit>; 3] = [const { HoldingSlot::new() }; 3];
static SUCCESSOR_PATH: [HoldingSlot<FlatPermit>; 3] = [const { HoldingSlot::new() }; 3];
static DATA_MAINTENANCE: CareRequest = CareRequest::new();
static MAPPING_ROOT: HoldingSlot<NestReserve> = HoldingSlot::new();
static MAPPING_CHILD: HoldingSlot<NestReserve> = HoldingSlot::new();
static MAINTENANCE_NEST: HoldingSlot<NestReserve> = HoldingSlot::new();
static MAINTENANCE_SPACE: CageStorage = CageStorage::new();
static STAGING_CONTROL: HoldingSlot<FlatPermit> = HoldingSlot::new();
static STAGING_SUCCESSOR: HoldingSlot<FlatPermit> = HoldingSlot::new();
static STAGING_OLD_PERMIT: HoldingSlot<FlatPermit> = HoldingSlot::new();
static STAGING_MAINTENANCE: CareRequest = CareRequest::new();
static REISSUE_MAINTENANCE: CareRequest = CareRequest::new();
static MAINTENANCE_COPY: CareCopy = CareCopy::new();
static MAINTENANCE_ZERO: CareZero = CareZero::new();

#[path = "flat_conversion.rs"]
mod flat_conversion;
#[path = "flat_recoverable.rs"]
pub(super) mod flat_recoverable;
#[path = "mapping_target.rs"]
mod mapping_target;
#[path = "shared_access.rs"]
mod shared_access;

type Table = (&'static TableStore, TableId);

struct StagingFlat {
    home: CageOwner,
    position: &'static ObjectSlot<hold::FlatObject<()>>,
    publication: Published<hold::FlatObject<()>>,
    slot: &'static FlatStorage,
    flat: Flat,
    issuer: FlatIssuer,
    delete: FlatDelete,
    hold: HoldingAccess<FlatPermit>,
}

#[derive(Clone, Copy)]
struct OrdinaryGrants {
    hold: HoldingAccess<FlatPermit>,
    release: HoldingAccess<FlatPermit>,
}

fn ordinary_grant(
    flat: &Flat,
    issuer: &FlatIssuer,
    flat_supply: &'static PendPool<FlatPermit>,
    receiver: &'static HoldingSlot<FlatPermit>,
    window: PageRange,
    right: FlatRight,
) -> HoldingAccess<FlatPermit> {
    issuer
        .issue(
            flat,
            RootSupply::new(flat_supply, receiver),
            window,
            right,
            Fast,
        )
        .unwrap()
        .0
}

fn retire_flat(
    home: &CageOwner,
    position: &'static ObjectSlot<hold::FlatObject<()>>,
    object: &Published<hold::FlatObject<()>>,
) {
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = position.returned().unwrap().unwrap();
    let _ = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

fn settle_slot(ticket: SlotRequestId, expected: Option<SlotResult>) {
    let receipt = ticket.receipt().unwrap();
    assert_eq!(receipt.map(|receipt| receipt.result), expected);
    if let Some(receipt) = receipt {
        ticket.acknowledge(receipt).unwrap();
    } else {
        ticket.cancel().unwrap();
    }
}

fn hold(
    flat: &Flat,
    at: PageOffset,
    source: &Published<CellObject>,
    cell: CellId,
    grant: HoldingAccess<FlatPermit>,
) -> Result<HeldAt, hold::Error> {
    let ticket = SLOT_REQUEST
        .prepare(
            SlotOperation::hold_shared(
                flat.id(),
                at,
                grant.reference(),
                source.publication_id(),
                cell,
            ),
            Fast,
        )
        .unwrap();
    let result = flat.hold_shared(at, source, cell, grant, ticket, Fast);
    settle_slot(ticket, result.ok().map(SlotResult::Held));
    result
}

fn transfer(
    flat: &Flat,
    source: HeldAt,
    target: &Flat,
    at: PageOffset,
    grant: HoldingAccess<FlatPermit>,
    hold: HoldingAccess<FlatPermit>,
) -> Result<HeldAt, hold::Error> {
    let ticket = SLOT_REQUEST
        .prepare(
            SlotOperation::transfer(source, grant.reference(), target.id(), at, hold.reference()),
            Fast,
        )
        .unwrap();
    let result = flat.transfer(source, target, at, grant, hold, ticket, Fast);
    settle_slot(ticket, result.ok().map(SlotResult::Transferred));
    result
}

fn release(
    flat: &Flat,
    held: HeldAt,
    cell: CellId,
    grant: HoldingAccess<FlatPermit>,
    returning: &'static CellReturn,
) -> Result<(), hold::Error> {
    let ticket = SLOT_REQUEST
        .prepare(
            SlotOperation::release(held, grant.reference(), returning),
            Fast,
        )
        .unwrap();
    let result = flat.release(held, returning, grant, ticket, Fast);
    settle_slot(
        ticket,
        result.ok().map(|()| SlotResult::Released { held, cell }),
    );
    result
}

fn range(start: u64, end: u64) -> InternalRange {
    InternalRange::new(InternalAddress::new(start), InternalAddress::new(end)).unwrap()
}

// The actual supplied terminal table's original coherent identity mapping
// stays resident. These diagnostics only read its real hardware descriptor.
pub(super) unsafe fn descriptor(table: Table, address: u64) -> u64 {
    let physical = table.0.material(table.1).unwrap().1.start();
    let words = core::ptr::with_exposed_provenance::<u64>(physical.get() as usize);
    let index = ((address >> 12) & 511) as usize;
    u64::from_le(unsafe { words.wrapping_add(index).read_volatile() })
}

#[path = "../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;

#[inline(never)]
unsafe fn publish_shared(
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellStorage,
    spending: &'static InitialSpend,
    construction: &'static AllocationConstruction,
    storage: &'static CageStorage,
    position: &'static ObjectSlot<CellObject>,
    returning: &'static CellReturn,
) -> (CageOwner, Published<CellObject>, CellId, AllocationId) {
    let (material, spending, closing) =
        unsafe { allocation::allocate(allowance, physical, mapped, spending, construction) };
    let allocation = material.id();
    let private = slot.create_private(spending, material, Fast).ok().unwrap();
    let cell = private.id();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let home = storage.create().unwrap();
    let object = private
        .publish_in(home.directory(), position, returning, Fast)
        .ok()
        .unwrap();
    (home, object, cell, allocation)
}

#[inline(never)]
unsafe fn check_denied_audience(
    owner: &mut Custody<'_, '_>,
    span: mapping::SpanId,
    virtual_address: InternalAddress,
    authority: HoldingAccess<CellPermit>,
    bytes: ByteRange,
    first: grip::Id,
) -> grip::Id {
    // Both Decks are open. Only the primary has this installed tree.
    // A valid physical grant for the other Deck cannot reach it.
    assert_eq!(
        unsafe { owner.map(span, virtual_address, &FIRST_ACCESS, first, Fast) },
        Err(mapping::Error::Cell(material::Error::Scope))
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(first)));
    owner.cancel_preparation(Fast).unwrap();
    FIRST_ACCESS.cancel(first, Fast).unwrap();
    metal::boot::treaty::write("PASS cell-audience other-context-denied=1 original-returned=1\n");
    FIRST_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap()
}

/// The fixture retains the original RAM, compatible Normal identity
/// mapping and exclusive local native scope until all accesses settle.
#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    nest: &'static mapping::NestStorage,
    pager: limen_server::basis::pend::HoldingAccess<mapping::DeckPermit>,
    other_deck: Option<mapping::DeckId>,
    allowance: &Allowance,
    physical: PhysicalRange,
    staging: PhysicalRange,
    #[cfg(not(target_arch = "riscv64"))] issue_material: PhysicalRange,
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
    #[cfg(not(target_arch = "riscv64"))] deck_supply: &'static PendPool<mapping::DeckPermit>,
    #[cfg(not(target_arch = "riscv64"))] delivery_supplies: (
        &'static PendPool<limen_server::basis::pager::delivery::Push>,
        &'static PendPool<limen_server::basis::pager::delivery::Pull>,
    ),
    address: u64,
    roots: &[Table],
    links: &[(Table, usize, Table)],
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    load: impl Fn(u64) -> u64,
    store: impl Fn(u64, u64),
    read_only: impl Fn(u64, PhysicalAddress, u64),
) {
    let balance = allowance.balance().unwrap();
    let (slot, cursor, cell) = unsafe {
        check_translations(
            owner,
            other_deck,
            allowance,
            physical,
            address,
            roots,
            links,
            mapped,
            &load,
            &store,
            &read_only,
            supply,
            reserve_supply,
        )
    };
    let (left, right) = (links[0].2, links[1].2);
    unsafe {
        check_cell_closure(
            owner,
            allowance,
            physical,
            mapped,
            slot,
            cursor,
            cell,
            staging,
            [left, right],
            address,
            &load,
            &store,
            supply,
            flat_supply,
            reserve_supply,
        )
    };
    unsafe {
        flat_conversion::check(
            owner,
            allowance,
            physical,
            mapped,
            address,
            &load,
            &store,
            supply,
            flat_supply,
        )
    };
    #[cfg(target_arch = "riscv64")]
    let _ = (nest, pager);
    #[cfg(not(target_arch = "riscv64"))]
    unsafe {
        flat_recoverable::check(
            owner,
            nest,
            pager,
            allowance,
            physical,
            issue_material,
            mapped,
            address,
            &load,
            &store,
            supply,
            flat_supply,
            reserve_supply,
            deck_supply,
            delivery_supplies,
        )
    };
    static IMAGE: image::Image = image::Image::new();
    unsafe {
        image::check(
            &IMAGE,
            owner,
            allowance,
            physical,
            mapped,
            slot,
            address,
            links[0].2,
            supply,
            |_| {},
        )
    };
    unsafe {
        shared_access::check(
            owner, allowance, physical, mapped, slot, address, &load, &store, supply,
        )
    };
    assert_eq!(allowance.balance(), Ok(balance));
    metal::boot::treaty::write(
        "PASS pend-revoke native-retirement=1 deregistered=1 source-refunded=1 ancestor-settlement=1\n",
    );
    metal::boot::treaty::write(
        "PASS ordinary-mapping allocation=1 zero=1 joint=1 conflict=1 capacity=1 rw=1 remap=1 close=1 revoke=1 finish=1 refund=1 supply=1 leaves=2 partial=1 forest=1 cross-table=1 protect=1 protect-cancel=1 expand=1 expand-cancel=1 cell-close=1\n",
    );
}

// Release the mapping scenario frame before exercising the independent
// maintenance, recovery and retirement paths on the funded guest stack.
#[inline(never)]
unsafe fn check_translations(
    owner: &mut Custody<'_, '_>,
    other_deck: Option<mapping::DeckId>,
    allowance: &Allowance,
    physical: PhysicalRange,
    address: u64,
    roots: &[Table],
    links: &[(Table, usize, Table)],
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    load: impl Fn(u64) -> u64,
    store: impl Fn(u64, u64),
    read_only: impl Fn(u64, PhysicalAddress, u64),
    supply: &'static PendPool<CellPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
) -> (&'static CellStorage, grip::Scan, CellId) {
    const PAGE: u64 = 4096;
    const LENGTH: u64 = 2 * PAGE;
    assert_eq!(physical.length(), ByteLength::new(LENGTH));
    assert!(physical.start().get().is_multiple_of(LENGTH));
    let balance = allowance.balance().unwrap();
    let slot: &'static CellStorage = unsafe {
        (&mut *(&raw mut DATA_CELL))
            .write(CellStorage::for_general(&mut *(&raw mut DATA_ACCESSES)).unwrap())
    };
    metal::boot::treaty::write("BEGIN ordinary cell publication\n");
    let (home, object, cell, allocation) = unsafe {
        publish_shared(
            allowance,
            physical,
            mapped,
            slot,
            &DATA_SPENDING,
            &DATA_ALLOCATION,
            &TRANSLATION_HOME,
            &TRANSLATION_OBJECT,
            &TRANSLATION_RETURN,
        )
    };
    assert_eq!(TRANSLATION_RETURN.reservation(), Ok(Some(cell)));
    metal::boot::treaty::write("PASS ordinary cell publication\n");
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(LENGTH)).unwrap();
    let request = material::grip::Spec::for_admitted(
        owner.deck(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    assert_eq!(
        object
            .issue_access(
                RootSupply::new(supply, &TRANSLATION_PHYSICAL),
                bytes,
                material::grip::Spec::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ_EXECUTE,
                ),
                Fast,
            )
            .err(),
        Some(material::Error::Scope)
    );
    let (authority, _) = object
        .issue_access(
            RootSupply::new(supply, &TRANSLATION_PHYSICAL),
            bytes,
            request,
            Fast,
        )
        .unwrap();
    let virtual_range = range(address, address + 2 * LENGTH);
    let (parent_holding, revoker) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(reserve_supply, &MAPPING_ROOT),
            limen_server::basis::nest::logical_range(virtual_range),
            Fast,
        )
        .unwrap();
    let (authorization, _) = owner
        .reserve_issuer()
        .derive_reserve(
            parent_holding,
            reserve_supply,
            &MAPPING_CHILD,
            limen_server::basis::nest::logical_range(virtual_range),
            Fast,
        )
        .unwrap();
    assert!(
        owner
            .missing_table(None, InternalAddress::new(address), Fast)
            .unwrap()
            .is_some()
    );
    let span = owner
        .reserve_span_authorized(
            limen_server::basis::nest::logical_range(virtual_range),
            authorization,
            Fast,
        )
        .unwrap();
    assert_eq!(
        owner.missing_table(None, InternalAddress::new(address), Fast),
        Err(mapping::Error::Conflict)
    );
    let other = other_deck.map(|deck| {
        let request = material::grip::Spec::for_admitted(
            deck,
            owner.qualification().id(),
            Rights::READ_WRITE,
        );
        object
            .issue_access(
                RootSupply::new(supply, &TRANSLATION_OTHER),
                bytes,
                request,
                Fast,
            )
            .unwrap()
            .0
    });
    let first = FIRST_ACCESS
        .prepare(
            other.unwrap_or(authority),
            bytes,
            material::grip::Spec::for_admitted(
                other_deck.unwrap_or(owner.deck()),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    let second = SECOND_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ,
            ),
            Fast,
        )
        .unwrap();
    let virtual_address = InternalAddress::new(address);
    let other_address = InternalAddress::new(address + LENGTH);
    assert!(!roots.is_empty() && !links.is_empty());
    let extent = range(address, address + LENGTH);
    let last_address = InternalAddress::new(address + PAGE);
    assert!(
        owner
            .missing_table(span, virtual_address, Fast)
            .unwrap()
            .is_some()
    );
    assert!(
        owner
            .missing_table(span, last_address, Fast)
            .unwrap()
            .is_some()
    );
    assert_eq!(
        unsafe { owner.map(span, virtual_address, &FIRST_ACCESS, first, Fast) },
        Err(mapping::Error::Table(TableError::Scope))
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(first)));
    assert_eq!(
        unsafe {
            owner.supply_paths(
                span,
                limen_server::basis::nest::logical_range(extent),
                &[],
                Fast,
            )
        },
        Err(mapping::Error::Table(TableError::Layout))
    );
    if roots.len() == 2 {
        assert_eq!(
            unsafe {
                owner.supply_paths(
                    span,
                    limen_server::basis::nest::logical_range(extent),
                    &roots[..1],
                    Fast,
                )
            },
            Err(mapping::Error::Table(TableError::Layout))
        );
        assert_eq!(
            unsafe {
                owner.supply_paths(
                    span,
                    limen_server::basis::nest::logical_range(extent),
                    &[roots[0], roots[0]],
                    Fast,
                )
            },
            Err(mapping::Error::Table(TableError::Scope))
        );
    }

    // Build every actual private branch except the final one. Even when
    // the first root is fully prepared, no live prefix may be accepted.
    let (last, prefix) = links.split_last().expect("real supplied branches");
    for &((parent, parent_id), index, (child, child_id)) in prefix {
        parent
            .link_child(parent_id, index, child, child_id, Fast)
            .unwrap();
    }
    assert_eq!(
        unsafe {
            owner.supply_paths(
                span,
                limen_server::basis::nest::logical_range(extent),
                roots,
                Fast,
            )
        },
        Err(mapping::Error::Table(TableError::Layout))
    );
    for &(root, id) in roots {
        assert!(read_private(root, id, 0, Fast).is_ok());
    }
    assert!(
        owner
            .missing_table(span, virtual_address, Fast)
            .unwrap()
            .is_some()
    );
    assert!(
        owner
            .missing_table(span, last_address, Fast)
            .unwrap()
            .is_some()
    );
    let &((parent, parent_id), index, (child, child_id)) = last;
    // The alternate entry is distinct from either required index in this
    // bounded two-leaf scenario.
    let wrong = index ^ 2;
    parent
        .link_child(parent_id, wrong, child, child_id, Fast)
        .unwrap();
    assert_eq!(
        unsafe {
            owner.supply_paths(
                span,
                limen_server::basis::nest::logical_range(extent),
                roots,
                Fast,
            )
        },
        Err(mapping::Error::Table(TableError::Layout))
    );
    assert_eq!(parent.unlink_child(parent_id, wrong, Fast), Ok(child_id));
    parent
        .link_child(parent_id, index, child, child_id, Fast)
        .unwrap();
    assert_eq!(
        unsafe {
            owner.supply_paths(
                span,
                limen_server::basis::nest::logical_range(range(
                    address + 2 * LENGTH,
                    address + 3 * LENGTH,
                )),
                roots,
                Fast,
            )
        },
        Err(mapping::Error::Scope)
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(first)));
    metal::boot::treaty::write("BEGIN ordinary table supply\n");
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    unsafe {
        owner.supply_paths(
            None,
            limen_server::basis::nest::logical_range(extent),
            roots,
            Fast,
        )
    }
    .unwrap();
    for address in [virtual_address, last_address] {
        assert_eq!(
            owner.missing_table(None, address, Fast),
            Err(mapping::Error::Table(TableError::State))
        );
    }
    assert_eq!(
        unsafe { owner.map(None, virtual_address, &FIRST_ACCESS, first, Fast,) },
        Err(mapping::Error::Table(TableError::State))
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(first)));
    for &(root, id) in roots {
        assert_eq!(read_private(root, id, 0, Fast), Err(TableError::State));
    }
    for &(_, _, (child, id)) in links {
        assert_eq!(read_private(child, id, 0, Fast), Err(TableError::State));
    }
    unsafe { owner.advance_supply(Fast) }.unwrap();
    let span = owner
        .reserve_span_authorized(
            limen_server::basis::nest::logical_range(virtual_range),
            authorization,
            Fast,
        )
        .unwrap();
    metal::boot::treaty::write("PASS ordinary table supply\n");
    assert_eq!(owner.missing_table(span, virtual_address, Fast), Ok(None));
    assert_eq!(owner.missing_table(span, last_address, Fast), Ok(None));
    assert_eq!(
        unsafe {
            owner.supply_paths(
                span,
                limen_server::basis::nest::logical_range(extent),
                roots,
                Fast,
            )
        },
        Err(mapping::Error::Table(TableError::Occupied))
    );
    let first = match other_deck {
        Some(_) => unsafe {
            check_denied_audience(owner, span, virtual_address, authority, bytes, first)
        },
        None => first,
    };
    if let Some(other) = other {
        other.release().unwrap();
        cell_authority::root(supply, &object, other.pend_id())
            .reclaim(Fast)
            .unwrap();
    }
    let mapped_view =
        unsafe { owner.map(span, virtual_address, &FIRST_ACCESS, first, Fast) }.unwrap();
    assert_eq!(FIRST_ACCESS.observe(), Ok(None));
    let first_view = mapped_view;
    let accepted = owner.nest().observe_view(first_view).unwrap();
    assert_eq!(first_view.memo(), mapped_view.memo());
    assert_eq!(first_view.deck(), owner.deck());
    assert_eq!(first_view.deck().nest(), owner.id());
    assert_eq!(accepted.phase(), ViewPhase::Installing);
    assert_eq!(accepted.access(), first);
    assert_eq!(accepted.rights, Rights::READ_WRITE);
    assert_eq!(accepted.revision(), 1);
    assert_eq!(accepted.target(), None);
    assert_eq!(
        accepted.range,
        limen_server::basis::nest::logical_range(range(address, address + LENGTH))
    );
    assert_eq!(
        unsafe { owner.map(span, virtual_address, &SECOND_ACCESS, second, Fast) },
        Err(mapping::Error::Conflict)
    );
    assert_eq!(
        unsafe { owner.map(span, other_address, &SECOND_ACCESS, second, Fast) },
        Err(mapping::Error::Capacity)
    );
    assert_eq!(SECOND_ACCESS.observe(), Ok(Some(second)));

    // Cancel after the first real leaf was made, but before the second.
    // The full address range and the accepted physical use remain occupied.
    assert_eq!(
        unsafe { owner.advance_view(first_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        owner.nest().observe_view(first_view).unwrap().phase(),
        ViewPhase::Installing
    );
    assert_eq!(load(address), 0);
    assert_eq!(
        unsafe { owner.begin_prune(virtual_address, Fast) },
        Err(mapping::Error::Busy)
    );
    assert_eq!(
        owner.nest().unproject(first_view, accepted.revision() + 1),
        Err(mapping::Error::State)
    );
    assert_eq!(owner.nest().observe_view(first_view), Ok(accepted));
    owner
        .nest()
        .unproject(first_view, accepted.revision())
        .unwrap();
    assert_eq!(
        unsafe { owner.advance_view(first_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.map(span, virtual_address, &SECOND_ACCESS, second, Fast) },
        Err(mapping::Error::Conflict)
    );
    let mut cancelled = None;
    assert_eq!(TRANSLATION_RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(TRANSLATION_RETURN.observe(), Ok(None));
    assert_eq!(
        unsafe { TRANSLATION_RETURN.retire(cell, &mut cancelled, Fast) },
        Err(material::Error::Scope)
    );
    assert!(cancelled.is_none());
    assert_eq!(
        unsafe { owner.advance_view(first_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner.nest().observe_view(first_view),
        Err(mapping::Error::Gone)
    );
    let first = FIRST_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    let complete = unsafe { owner.map(span, virtual_address, &FIRST_ACCESS, first, Fast) }.unwrap();
    assert_ne!(complete, mapped_view);
    assert_eq!(
        unsafe { owner.advance_view(complete, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_view(complete, Fast) },
        Ok(ViewProgress::Active)
    );
    let mapped_view = complete;
    let projected_view = mapped_view;
    assert_ne!(projected_view, first_view);
    assert_ne!(projected_view.consumer(), first_view.consumer());
    assert_eq!(
        owner.nest().unproject(first_view, accepted.revision()),
        Err(mapping::Error::Gone)
    );
    assert_eq!(load(address), 0);
    assert_eq!(load(address + PAGE), 0);
    let written = 0x1742_ace0_dad0_3210u64;
    let adjacent = 0xe84b_9913_1020_321fu64;
    store(address, written);
    store(address + PAGE, adjacent);
    assert_eq!(
        unsafe { owner.begin_prune(virtual_address, Fast) },
        Ok(None)
    );
    assert_eq!(unsafe { owner.begin_prune(last_address, Fast) }, Ok(None));
    assert_eq!(links.len(), 2);
    let left = links[0].2;
    let right = links[1].2;
    let before = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(before.revision(), 1);
    assert_eq!(before.rights, Rights::READ_WRITE);
    assert_eq!(
        owner.begin_protect(
            projected_view,
            before.revision() + 1,
            Rights::READ,
            None,
            Fast
        ),
        Err(mapping::Error::State)
    );
    // The observer may predate an applied change. Its attachment revision
    // must survive even though the settled revision is then different.
    static HISTORY: mapping::ViewRetirement = mapping::ViewRetirement::new();
    owner
        .nest()
        .observe_view_retirement(projected_view, before.revision(), &HISTORY, Fast)
        .unwrap();
    let revision = owner
        .begin_protect(projected_view, before.revision(), Rights::READ, None, Fast)
        .unwrap();
    assert_eq!(revision, before.revision() + 1);
    let pending = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(pending.phase(), ViewPhase::Protecting);
    assert_eq!(pending.target(), Some((revision, Rights::READ)));
    assert_eq!(pending.target_access(), None);
    assert_eq!(pending.revision(), before.revision());
    assert_eq!(pending.access(), before.access());
    assert_eq!(
        owner.begin_protect(projected_view, before.revision(), Rights::READ, None, Fast),
        Err(mapping::Error::Busy)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(unsafe { descriptor(left, address) }, 0);
    assert_ne!(unsafe { descriptor(right, address + PAGE) }, 0);
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    // The entire original range is broken before even the first Make.
    assert_eq!(unsafe { descriptor(left, address) }, 0);
    assert_eq!(unsafe { descriptor(right, address + PAGE) }, 0);
    assert_eq!(
        unsafe { owner.map(span, virtual_address, &SECOND_ACCESS, second, Fast) },
        Err(mapping::Error::Conflict)
    );
    assert_eq!(SECOND_ACCESS.observe(), Ok(Some(second)));
    assert_eq!(
        unsafe { owner.begin_prune(virtual_address, Fast) },
        Err(mapping::Error::Busy)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    read_only(address, physical.start(), unsafe {
        descriptor(left, address)
    });
    assert_eq!(unsafe { descriptor(right, address + PAGE) }, 0);
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Active)
    );
    let after = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(after.phase(), ViewPhase::Active);
    assert_eq!(after.revision(), revision);
    assert_eq!(after.rights, Rights::READ);
    assert_eq!(after.access(), before.access());
    assert_eq!(after.target(), None);
    assert_eq!(after.target_access(), None);
    read_only(address, physical.start(), unsafe {
        descriptor(left, address)
    });
    read_only(
        address + PAGE,
        physical.start().advance(ByteLength::new(PAGE)).unwrap(),
        unsafe { descriptor(right, address + PAGE) },
    );
    assert_eq!(load(address), written);
    assert_eq!(load(address + PAGE), adjacent);
    let second = unsafe {
        check_expansion(
            owner,
            authority,
            bytes,
            mapped_view,
            second,
            [left, right],
            address,
        )
    };
    store(address, written);
    store(address + PAGE, adjacent);
    assert_eq!(load(address), written);
    assert_eq!(load(address + PAGE), adjacent);
    // After narrowing in place the expansion above has replaced the use.
    let expanded = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(expanded.revision(), revision + 1);
    assert_ne!(expanded.access(), before.access());
    owner.nest().begin_unmap(mapped_view.memo()).unwrap();
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Removing
    );
    let mut retired = None;
    assert_eq!(TRANSLATION_RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(TRANSLATION_RETURN.observe(), Ok(None));
    assert_eq!(
        unsafe { TRANSLATION_RETURN.retire(cell, &mut retired, Fast) },
        Err(material::Error::Scope)
    );
    assert!(retired.is_none());
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Removing
    );
    assert_eq!(TRANSLATION_RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(TRANSLATION_RETURN.observe(), Ok(None));
    assert_eq!(
        unsafe { TRANSLATION_RETURN.retire(cell, &mut retired, Fast) },
        Err(material::Error::Scope)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner.nest().observe_view(projected_view),
        Err(mapping::Error::Gone)
    );

    let applied = HISTORY.observe(projected_view).unwrap().unwrap();
    assert_eq!(applied.observed_revision, before.revision());
    assert_eq!(applied.revision(), expanded.revision());
    assert_eq!(applied.access(), expanded.access());
    assert_eq!(applied.target_revision(), None);
    assert_eq!(applied.target_access(), None);
    HISTORY.acknowledge(applied).unwrap();

    unsafe {
        mapping_target::check(
            owner,
            span,
            virtual_address,
            cell,
            authority,
            &read_only,
            left,
            physical.start(),
            adjacent,
        )
    };

    // A second change loses to Unmap after the first target Make.
    // Both the old and possible target effects must be retired by the
    // original View. The target revision must never become Active.
    let fresh = FIRST_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    let changed = unsafe { owner.map(span, virtual_address, &FIRST_ACCESS, fresh, Fast) }.unwrap();
    assert_eq!(
        unsafe { owner.advance_view(changed, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_view(changed, Fast) },
        Ok(ViewProgress::Active)
    );
    let projected_view = changed;
    let old = owner.nest().observe_view(projected_view).unwrap();
    owner
        .nest()
        .observe_view_retirement(projected_view, old.revision(), &HISTORY, Fast)
        .unwrap();
    assert_eq!(HISTORY.acknowledge(applied), Err(mapping::Error::Gone));
    assert_eq!(
        owner.begin_protect(projected_view, old.revision(), Rights::READ, None, Fast),
        Ok(old.revision() + 1)
    );
    for _ in 0..3 {
        assert_eq!(
            unsafe { owner.advance_view(projected_view, Fast) },
            Ok(ViewProgress::Pending)
        );
    }
    read_only(address, physical.start(), unsafe {
        descriptor(left, address)
    });
    assert_eq!(unsafe { descriptor(right, address + PAGE) }, 0);
    owner.nest().begin_unmap(changed.memo()).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    let closing = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(closing.phase(), ViewPhase::Removing);
    assert_eq!(closing.revision(), old.revision());
    assert_eq!(closing.access(), fresh);
    assert_eq!(TRANSLATION_RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(TRANSLATION_RETURN.observe(), Ok(None));
    assert_eq!(
        unsafe { TRANSLATION_RETURN.retire(cell, &mut retired, Fast) },
        Err(material::Error::Scope)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner.nest().observe_view(projected_view),
        Err(mapping::Error::Gone)
    );
    assert_eq!(unsafe { descriptor(left, address) }, 0);
    assert_eq!(unsafe { descriptor(right, address + PAGE) }, 0);

    // An interrupted narrowing has a real withdrawn successor, even
    // though it has no replacement access. Reuse cannot change this fact.
    let withdrawn = HISTORY.observe(projected_view).unwrap().unwrap();
    assert_eq!(withdrawn.observed_revision, old.revision());
    assert_eq!(withdrawn.revision(), old.revision());
    assert_eq!(withdrawn.target_revision(), Some(old.revision() + 1));
    assert_eq!(withdrawn.access(), fresh);
    assert_eq!(withdrawn.target_access(), None);
    let replacement =
        unsafe { owner.map(span, virtual_address, &SECOND_ACCESS, second, Fast) }.unwrap();
    assert_ne!(mapped_view, replacement);
    assert_eq!(HISTORY.observe(replacement), Err(mapping::Error::Gone));
    assert_eq!(HISTORY.acknowledge(applied), Err(mapping::Error::Gone));
    assert_eq!(HISTORY.observe(projected_view), Ok(Some(withdrawn)));
    HISTORY.acknowledge(withdrawn).unwrap();
    assert_eq!(
        owner.nest().begin_unmap(mapped_view.memo()),
        Err(mapping::Error::Gone)
    );
    assert_eq!(
        unsafe { owner.advance_view(replacement, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_view(replacement, Fast) },
        Ok(ViewProgress::Active)
    );
    assert_eq!(load(address), written);
    assert_eq!(load(address + PAGE), adjacent);
    // Cancel expansion in each of the two actual native stages. No
    // subsequent Make is allowed, and both accepted records must settle.
    let replacement = unsafe {
        check_expansion_retirement(
            owner,
            cell,
            authority,
            bytes,
            span,
            replacement,
            [left, right],
            address,
        )
    };
    // Revoke a distinct physical branch for the unaccepted replacement.
    // The current projection retains its own live physical registration.
    let (late_authority, late_revoker) = object
        .issue_access(
            RootSupply::new(supply, &TRANSLATION_LATE),
            bytes,
            request,
            Fast,
        )
        .unwrap();
    let late = FIRST_ACCESS
        .prepare(late_authority, bytes, request, Fast)
        .unwrap();
    late_revoker.revoke().unwrap();
    let projected_view = replacement;
    let before = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(
        owner.begin_protect(
            projected_view,
            before.revision(),
            Rights::READ_WRITE,
            Some((&FIRST_ACCESS, late)),
            Fast,
        ),
        Err(mapping::Error::Cell(material::Error::Pend(
            pend::Error::Revoked
        )))
    );
    assert_eq!(owner.nest().observe_view(projected_view), Ok(before));
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(late)));
    // The independently revoked preparation branch cannot remove the current use.
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Active
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Active)
    );
    revoker.revoke().unwrap();
    assert_eq!(
        owner.begin_protect(
            projected_view,
            before.revision(),
            Rights::READ_WRITE,
            Some((&FIRST_ACCESS, late)),
            Fast,
        ),
        Err(mapping::Error::Pend(pend::Error::Revoked)),
    );
    assert_eq!(before.phase(), ViewPhase::Active);
    assert_eq!(owner.nest().observe_view(projected_view), Ok(before));
    // Even before the ancestor's discovery cursor reaches this projection,
    // a fresh native step retires it and cannot report the old access Active.
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Removing
    );
    // Recover the exact root from its original Pool. The weak observation
    // retains no holding or dispatch hint, including after child handoff.
    let original_root = reserve_authority::root(owner, reserve_supply, parent_holding.pend_id());
    for _ in 0..3 {
        assert_eq!(
            owner
                .nest()
                .locate(owner.id())
                .advance_revoke(&original_root.resume_revocation().unwrap().unwrap(), Fast),
            Ok(RevocationProgress::Pending),
        );
    }
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Removing
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&original_root.resume_revocation().unwrap().unwrap(), Fast),
        Ok(RevocationProgress::Pending),
    );
    authorization.release().unwrap();
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&original_root.resume_revocation().unwrap().unwrap(), Fast),
        Ok(RevocationProgress::Pending),
    );
    metal::boot::treaty::write(
        "PASS pend-revoke ancestor=1 span-handoff=1 mapping-handoff=1 retained=1\n",
    );
    assert_eq!(owner.finish_release_span(span), Err(mapping::Error::Busy));
    // Shutting keeps the reservation in the interval index until even the
    // last Removing projection has actually returned its access.
    assert_eq!(
        owner
            .nest()
            .observe_memo(projected_view.memo())
            .unwrap()
            .placement,
        Some(span)
    );
    assert_eq!(
        unsafe { owner.map(span, other_address, &FIRST_ACCESS, late, Fast) },
        Err(mapping::Error::Shut)
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(late)));
    assert_eq!(owner.finish_release_span(span), Err(mapping::Error::Busy));
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    owner.finish_release_span(span).unwrap();
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&original_root.resume_revocation().unwrap().unwrap(), Fast),
        Ok(RevocationProgress::Pending),
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .advance_revoke(&original_root.resume_revocation().unwrap().unwrap(), Fast),
        Ok(RevocationProgress::Settled),
    );
    parent_holding.release().unwrap();
    assert_eq!(original_root.reclaim(Fast), Err(pend::Error::References));
    assert_eq!(
        reserve_supply.advance_child_reclamation(&mut pend::RecordCursor::default(), 64, Fast),
        Ok(pend::RetirementProgress::Found(authorization.pend_id()))
    );
    original_root.reclaim(Fast).unwrap();
    let next_span = owner
        .reserve_span(limen_server::basis::nest::logical_range(virtual_range))
        .unwrap();
    assert_ne!(next_span, span);
    assert_eq!(
        unsafe { owner.map(next_span, virtual_address, &FIRST_ACCESS, late, Fast) },
        Err(mapping::Error::Cell(material::Error::Pend(
            pend::Error::Revoked
        )))
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(late)));
    // The rejected accept must also have released the actual leaf claim.
    owner.cancel_preparation(Fast).unwrap();
    let cursor = unsafe {
        retire_translation(
            owner,
            next_span,
            &home,
            &object,
            cell,
            allocation,
            physical,
            authority,
            late_authority,
            supply,
        )
    };
    assert_eq!(allowance.balance(), Ok(balance));
    (slot, cursor, cell)
}

// Keep physical return and Cage retirement temporaries out of the native
// mapping and protection paths.
#[inline(never)]
unsafe fn retire_translation(
    owner: &mut Custody<'_, '_>,
    next_span: mapping::SpanId,
    home: &CageOwner,
    object: &Published<CellObject>,
    cell: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
    authority: HoldingAccess<CellPermit>,
    late_authority: HoldingAccess<CellPermit>,
    supply: &'static PendPool<CellPermit>,
) -> grip::Scan {
    late_authority.release().unwrap();
    authority.release().unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = TRANSLATION_OBJECT.returned().unwrap().unwrap();
    let original = returned.take().unwrap();
    assert_eq!(original.id(), cell);
    original.release(Fast).ok().unwrap();
    cell_authority::root(supply, object, late_authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    cell_authority::root(supply, object, authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    assert_eq!(TRANSLATION_RETURN.observe(), Ok(Some(cell)));
    let mut retired = None;
    assert_eq!(
        unsafe { TRANSLATION_RETURN.retire(cell, &mut retired, Fast) },
        Err(material::Error::Access)
    );
    assert!(retired.is_none());
    let mut cursor = TRANSLATION_RETURN.closed_accesses(cell).unwrap();
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    assert_eq!(FIRST_ACCESS.observe(), Ok(None));
    owner.nest().begin_release_span(next_span).unwrap();
    owner.finish_release_span(next_span).unwrap();
    unsafe { TRANSLATION_RETURN.retire(cell, &mut retired, Fast) }.unwrap();
    assert_eq!(TRANSLATION_RETURN.observe(), Ok(None));
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let mut receipt = None;
    unsafe { retired.take().unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.take().unwrap();
    let returned = receipt.finish(Fast).unwrap();
    assert_eq!(returned.allocation, allocation);
    assert_eq!(returned.physical, physical);
    receipt.acknowledge().unwrap();
    cursor
}

// Shared placement does not tie the original Cage retirement to the
// Flat's physical exit.
#[inline(never)]
fn retire_placed(
    home: &CageOwner,
    object: &Published<CellObject>,
    position: &'static ObjectSlot<CellObject>,
    returning: &'static CellReturn,
    cell: CellId,
) {
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = position.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

/// Reuse the exact refunded physical range with a new Cell generation.
/// Close it while two accepted revisions are present and a target leaf
/// may be visible. The Cell discovery itself, not a test-side Unmap,
/// moves the original View into Removing.
#[inline(never)]
unsafe fn check_cell_closure(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellStorage,
    mut stale: grip::Scan,
    previous: CellId,
    staging: PhysicalRange,
    tables: [Table; 2],
    address: u64,
    load: &impl Fn(u64) -> u64,
    store: &impl Fn(u64, u64),
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
) {
    const PAGE: u64 = 4096;
    let balance = allowance.balance().unwrap();
    let (cell_home, object, cell, allocation) = unsafe {
        publish_shared(
            allowance,
            physical,
            mapped,
            slot,
            &CLOSING_SPENDING,
            &CLOSING_ALLOCATION,
            &DATA_HOME,
            &DATA_OBJECT,
            &DATA_RETURN,
        )
    };
    assert_ne!(cell, previous);
    assert_eq!(stale.advance(Fast), Err(material::Error::Scope));
    assert_eq!(DATA_RETURN.reservation(), Ok(Some(cell)));
    assert!(matches!(
        DATA_RETURN.closed_accesses(cell),
        Err(material::Error::Scope)
    ));
    let interval = range(address, address + 2 * PAGE);
    let reserved = owner
        .reserve_span(limen_server::basis::nest::logical_range(interval))
        .unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let request = material::grip::Spec::for_admitted(
        owner.deck(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let (authority, _) = object
        .issue_access(
            RootSupply::new(supply, &DATA_PHYSICAL),
            bytes,
            request,
            Fast,
        )
        .unwrap();
    let read = FIRST_ACCESS
        .prepare(authority, bytes, request, Fast)
        .unwrap();
    let write = SECOND_ACCESS
        .prepare(authority, bytes, request, Fast)
        .unwrap();
    let at = InternalAddress::new(address);
    assert_eq!(
        unsafe { owner.map(None, at, &FIRST_ACCESS, read, Fast) },
        Err(mapping::Error::Conflict),
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(read)));
    owner.nest().begin_release_span(reserved).unwrap();
    owner.finish_release_span(reserved).unwrap();
    let mapped_view = unsafe { owner.map(None, at, &FIRST_ACCESS, read, Fast) }.unwrap();
    assert_eq!(
        owner.reserve_span(limen_server::basis::nest::logical_range(interval)),
        Err(mapping::Error::Conflict)
    );
    assert_eq!(
        owner.nest().observe_view(mapped_view).unwrap().placement,
        None
    );
    let projected_view = mapped_view;
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Active)
    );
    // Populate real bytes through the admitted hardware translation.
    // Narrow it before the independent Flat transfer and drain scenario.
    store(address, 0x5678);
    store(address + 8, 0x1234);
    store(address + PAGE, 0xabcd);
    let revision = owner
        .nest()
        .observe_view(projected_view)
        .unwrap()
        .revision();
    owner
        .begin_protect(projected_view, revision, Rights::READ, None, Fast)
        .unwrap();
    for _ in 0..3 {
        assert_eq!(
            unsafe { owner.advance_view(projected_view, Fast) },
            Ok(ViewProgress::Pending)
        );
    }
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Active)
    );
    assert_eq!(load(address), 0x5678);
    assert_eq!(load(address + 8), 0x1234);
    assert_eq!(load(address + PAGE), 0xabcd);
    let original = owner.nest().observe_view(projected_view).unwrap();
    let granule = PageSize::new(PAGE).unwrap();
    let left_slot = unsafe {
        (&mut *(&raw mut LEFT_FLAT)).write(FlatStorage::new(&mut *(&raw mut LEFT_SLOTS)).unwrap())
    };
    let (left_home, left_position) = flat_home::supply!(6);
    let (left, left_issuer, left_publication, left_delete) = left_slot
        .publish_supervised(
            left_home.directory(),
            left_position,
            PageCount::new(1 << 32),
            granule,
            &LEFT_RETIREMENT,
            Fast,
        )
        .unwrap();
    let left_window = PageRange::new(PageOffset::new(0), PageOffset::new(1 << 32)).unwrap();
    let left_grants = OrdinaryGrants {
        hold: ordinary_grant(
            &left,
            &left_issuer,
            flat_supply,
            &LEFT_HOLD,
            left_window,
            FlatRight::Hold,
        ),
        release: ordinary_grant(
            &left,
            &left_issuer,
            flat_supply,
            &LEFT_RELEASE,
            left_window,
            FlatRight::Release,
        ),
    };
    let (left_transfer, transfer_revoker) = left_issuer
        .issue(
            &left,
            RootSupply::new(flat_supply, &LEFT_TRANSFER),
            left_window,
            FlatRight::Transfer,
            Fast,
        )
        .unwrap();
    let right_slot = unsafe {
        (&mut *(&raw mut RIGHT_FLAT)).write(FlatStorage::new(&mut *(&raw mut RIGHT_SLOTS)).unwrap())
    };
    let (home, position) = flat_home::supply!(8);
    let (right, issuer, publication, delete) = right_slot
        .publish_supervised(
            home.directory(),
            position,
            PageCount::new(8),
            granule,
            &RIGHT_RETIREMENT,
            Fast,
        )
        .unwrap();
    let right_window = PageRange::new(PageOffset::new(0), PageOffset::new(8)).unwrap();
    let right_hold = ordinary_grant(
        &right,
        &issuer,
        flat_supply,
        &RIGHT_HOLD,
        right_window,
        FlatRight::Hold,
    );
    let right_transfer = ordinary_grant(
        &right,
        &issuer,
        flat_supply,
        &RIGHT_TRANSFER,
        right_window,
        FlatRight::Transfer,
    );
    let staging_flat = StagingFlat {
        home,
        position,
        publication,
        slot: right_slot,
        flat: right,
        issuer,
        delete,
        hold: right_hold,
    };
    let right = &staging_flat.flat;
    let start = PageOffset::new((1 << 32) - 2);
    assert_eq!(
        hold(
            &left,
            PageOffset::new(start.get() + 1),
            &object,
            cell,
            left_grants.hold,
        ),
        Err(hold::Error::Scope)
    );
    let held_at = hold(&left, start, &object, cell, left_grants.hold).unwrap();
    let observed = left
        .inspect(PageOffset::new(start.get() + 1))
        .unwrap()
        .unwrap();
    assert_eq!(observed.held, held_at);
    assert_eq!(observed.cell, cell);
    assert_eq!(observed.physical, physical);
    assert_eq!(
        observed.range.length(),
        limen_treaty::model::PageCount::new(2)
    );
    assert_eq!(left.inspect(PageOffset::new(0)), Ok(None));
    assert_eq!(
        hold(right, PageOffset::new(0), &object, cell, right_hold),
        Err(hold::Error::Cell(material::Error::Access))
    );
    assert_eq!(DATA_RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(DATA_RETURN.observe(), Ok(None));
    let mut retired = None;
    assert_eq!(
        unsafe { DATA_RETURN.retire(cell, &mut retired, Fast) },
        Err(material::Error::Scope)
    );
    assert!(retired.is_none());
    assert_eq!(
        release(&left, held_at, cell, left_grants.release, &WRONG_RETURN),
        Err(hold::Error::Cell(material::Error::Scope))
    );
    assert_eq!(left.inspect(start).unwrap().unwrap().held, held_at);
    assert_eq!(
        transfer(
            &left,
            held_at,
            right,
            PageOffset::new(7),
            left_transfer,
            right_hold
        ),
        Err(hold::Error::Scope)
    );
    assert_eq!(left.inspect(start).unwrap().unwrap().held, held_at);
    let destination = PageOffset::new(3);
    let original_transfer = TRANSFER_REPLAY
        .prepare(
            SlotOperation::transfer(
                held_at,
                left_transfer.reference(),
                right.id(),
                destination,
                right_hold.reference(),
            ),
            Fast,
        )
        .unwrap();
    let moved = left
        .transfer(
            held_at,
            right,
            destination,
            left_transfer,
            right_hold,
            original_transfer,
            Fast,
        )
        .unwrap();
    assert_eq!(left.inspect(start), Ok(None));
    assert_eq!(
        right.inspect(PageOffset::new(4)).unwrap().unwrap().cell,
        cell
    );
    assert_eq!(
        transfer(
            &left,
            held_at,
            right,
            PageOffset::new(0),
            left_transfer,
            right_hold
        ),
        Err(hold::Error::Gone)
    );
    // Even transferring back to the same coordinate cannot revive HeldAt.
    let back = transfer(right, moved, &left, start, right_transfer, left_grants.hold).unwrap();
    assert_ne!(back, held_at);
    assert_eq!(
        release(&left, held_at, cell, left_grants.release, &DATA_RETURN),
        Err(hold::Error::Gone)
    );
    // Recover the original result after the slot was refilled and the
    // former TRANSFER authority revoked. The replay cannot move that Cell.
    transfer_revoker.revoke().unwrap();
    assert_eq!(
        left.transfer(
            held_at,
            right,
            destination,
            left_transfer,
            right_hold,
            original_transfer,
            Fast
        ),
        Ok(moved)
    );
    assert_eq!(
        left.transfer(
            held_at,
            right,
            PageOffset::new(4),
            left_transfer,
            right_hold,
            original_transfer,
            Fast
        ),
        Err(hold::Error::Scope)
    );
    settle_slot(original_transfer, Some(SlotResult::Transferred(moved)));
    left_transfer.release().unwrap();
    flat_authority::root(flat_supply, &left_publication, left_transfer.pend_id())
        .reclaim(Fast)
        .unwrap();
    right_transfer.release().unwrap();
    flat_authority::root(
        flat_supply,
        &staging_flat.publication,
        right_transfer.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
    assert_eq!(left.inspect(start).unwrap().unwrap().held, back);
    assert_eq!(right.inspect(destination), Ok(None));
    assert_eq!(owner.nest().observe_view(projected_view), Ok(original));
    assert_eq!(SECOND_ACCESS.observe(), Ok(Some(write)));

    // A maintenance round keeps this Slot and original physical
    // source, but retires both its accepted and unaccepted uses.
    metal::boot::treaty::write("BEGIN cell maintenance\n");
    let (mapped_view, read, write) = unsafe {
        check_maintenance(
            owner,
            &left,
            &left_issuer,
            &left_publication,
            back,
            &object,
            authority,
            bytes,
            mapped_view,
            write,
            tables,
            load,
            &staging_flat,
            left_grants,
            allowance,
            staging,
            mapped,
            supply,
            flat_supply,
            reserve_supply,
        )
    };
    left_grants.hold.release().unwrap();
    flat_authority::root(flat_supply, &left_publication, left_grants.hold.pend_id())
        .reclaim(Fast)
        .unwrap();
    left_grants.release.release().unwrap();
    flat_authority::root(
        flat_supply,
        &left_publication,
        left_grants.release.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
    let projected_view = mapped_view;
    let original = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(
        owner.begin_protect(
            projected_view,
            original.revision(),
            Rights::READ_WRITE,
            Some((&SECOND_ACCESS, write)),
            Fast
        ),
        Ok(original.revision() + 1)
    );
    for _ in 0..3 {
        assert_eq!(
            unsafe { owner.advance_view(projected_view, Fast) },
            Ok(ViewProgress::Pending)
        );
    }
    assert_ne!(unsafe { descriptor(tables[0], address) }, 0);
    assert_eq!(unsafe { descriptor(tables[1], address + PAGE) }, 0);

    left.begin_delete(left_delete, Fast).unwrap();
    assert_eq!(left.phase(), Ok(FlatPhase::Retiring));
    let cell_return = &DATA_RETURN;
    assert_eq!(cell_return.reservation(), Ok(Some(cell)));
    assert_eq!(left_delete.receiver().observe(), Ok(None));
    assert_eq!(
        left.advance_retirement(left_delete, Fast),
        Ok(hold::RetirementProgress::OriginalReturn(cell))
    );
    assert_eq!(left.inspect(start), Ok(None));
    assert_eq!(
        left.advance_retirement(left_delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    assert_eq!(left.phase(), Ok(FlatPhase::Retired));
    let left_closed = left_delete.receipt().unwrap().unwrap();
    assert_eq!(left_closed.flat(), left.id());
    assert_eq!(cell_return.observe(), Ok(Some(cell)));
    assert_eq!(left_delete.receiver().observe(), Ok(None));
    left_delete.acknowledge(left_closed, Fast).unwrap();
    retire_flat(&left_home, left_position, &left_publication);
    assert_eq!(left_delete.receipt(), Err(hold::Error::Gone));
    assert_eq!(cell_return.observe(), Ok(Some(cell)));
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Protecting
    );
    assert_eq!(
        FIRST_ACCESS.prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ
            ),
            Fast
        ),
        Err(material::Error::Shut)
    );
    // Before any discovery handoff, closure wins over the remaining Make.
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(unsafe { descriptor(tables[1], address + PAGE) }, 0);
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Removing
    );
    let mut cursor = cell_return.closed_accesses(cell).unwrap();
    let mut visited = [None; 2];
    for entry in &mut visited {
        let discovery = cursor.advance(Fast).unwrap();
        let grip::Step::Found((found, access)) = discovery else {
            panic!("original accepted Grip");
        };
        assert_eq!(found, projected_view.consumer());
        let other = if access == read {
            write
        } else {
            assert_eq!(access, write);
            read
        };
        // Mere discovery and an incorrect original access cannot advance
        // the cursor or make the original retirement claim disappear.
        assert_eq!(cursor.advance(Fast), Ok(discovery));
        assert_eq!(
            owner
                .nest()
                .locate(owner.id())
                .accept_closed_access(&mut cursor, found, other, Fast),
            Err(mapping::Error::Cell(material::Error::Scope))
        );
        assert_eq!(cursor.advance(Fast), Ok(discovery));
        owner
            .nest()
            .locate(owner.id())
            .accept_closed_access(&mut cursor, found, access, Fast)
            .unwrap();
        let closing = owner.nest().observe_view(projected_view).unwrap();
        assert_eq!(closing.phase(), ViewPhase::Removing);
        assert_eq!(closing.revision(), original.revision());
        assert_eq!(closing.access(), read);
        assert_eq!(closing.target_access(), Some(write));
        *entry = Some(access);
    }
    assert_ne!(visited[0], visited[1]);
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    assert_eq!(
        unsafe { cell_return.retire(cell, &mut retired, Fast) },
        Err(material::Error::Access)
    );
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        balance.occupied().get() + 2 * PAGE
    );
    assert_eq!(
        unsafe { cell_return.retire(cell, &mut retired, Fast) },
        Err(material::Error::Access)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner.nest().observe_view(projected_view),
        Err(mapping::Error::Gone)
    );
    assert_eq!(unsafe { descriptor(tables[0], address) }, 0);
    assert_eq!(unsafe { descriptor(tables[1], address + PAGE) }, 0);
    let reused = owner
        .reserve_span(limen_server::basis::nest::logical_range(interval))
        .unwrap();
    owner.nest().begin_release_span(reused).unwrap();
    owner.finish_release_span(reused).unwrap();
    metal::boot::treaty::write(
        "PASS standalone-mapping reserved-conflict=1 native-rw=1 retired-reuse=1\n",
    );
    // The invalidated external physical holding is not a disposition.
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = DATA_OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    assert!(core::ptr::eq(custody.placed_return().unwrap(), cell_return));
    assert!(returned.retire(Fast).is_err());
    unsafe { cell_return.retire(cell, &mut retired, Fast) }.unwrap();
    assert_eq!(cell_return.observe(), Ok(None));
    assert_eq!(cursor.advance(Fast), Err(material::Error::Scope));
    authority.release().unwrap();
    cell_authority::root(supply, &object, authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    cell_home.begin_close().unwrap();
    assert!((0..16).any(|_| cell_home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let mut receipt = None;
    unsafe { retired.take().unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.take().unwrap();
    let returned = receipt.finish(Fast).unwrap();
    assert_eq!(returned.allocation, allocation);
    assert_eq!(returned.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(left_delete.receipt(), Err(hold::Error::Gone));
    assert_eq!(allowance.balance(), Ok(balance));
    metal::boot::treaty::write(
        "PASS closed-cell prepared=1 discovery=1 exact-handoff=1 two-access=1 stale=1 refund=1 flat=1 transfer=1 held-at=1 maintenance=1 holding-replay=1\n",
    );
}

/// Drain one real active two-page Memo and its prepared expansion,
/// synchronize the coherent local RAM and reopen the same HeldAt/CellId.
/// A separate later permanent closure still tests accepted Protect uses.
#[inline(never)]
unsafe fn check_maintenance(
    owner: &mut Custody<'_, '_>,
    flat: &Flat,
    issuer: &FlatIssuer,
    publication: &Published<hold::FlatObject<()>>,
    held: HeldAt,
    object: &Published<CellObject>,
    authority: HoldingAccess<CellPermit>,
    bytes: ByteRange,
    mapped_view: ViewId,
    write: grip::Id,
    tables: [Table; 2],
    load: &impl Fn(u64) -> u64,
    staging_flat: &StagingFlat,
    target_grants: OrdinaryGrants,
    allowance: &Allowance,
    staging: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
) -> (ViewId, grip::Id, grip::Id) {
    let projected_view = mapped_view;
    let original = owner.nest().observe_view(projected_view).unwrap();
    let address = original.range.start();
    let last = address.get() + 4096;
    let before = flat.inspect(held.start).unwrap().unwrap();
    let (current_root, original_revoker) = issuer
        .issue(
            flat,
            RootSupply::new(flat_supply, &DATA_CONTROL),
            before.range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    let (successor_root, _) = issuer
        .issue(
            flat,
            RootSupply::new(flat_supply, &DATA_SUCCESSOR),
            before.range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    let deepen = |root, path: &'static [HoldingSlot<FlatPermit>; 3]| {
        let mut chain = [root; 4];
        for (index, receiver) in path.iter().enumerate() {
            chain[index + 1] = issuer
                .derive_maintenance(
                    flat,
                    chain[index],
                    flat_supply,
                    receiver,
                    before.range,
                    Fast,
                )
                .unwrap()
                .0;
        }
        chain
    };
    let current_chain = deepen(current_root, &CONTROL_PATH);
    let successor_chain = deepen(successor_root, &SUCCESSOR_PATH);
    let current = current_chain[3];
    let successor = successor_chain[3];
    let space = MAINTENANCE_SPACE.create().unwrap();
    let receive = space.reserve().unwrap();
    let handle = share_maintenance_to_cage(&issuer, flat, current, &space, receive, Fast).unwrap();
    let nest_receive = space.reserve().unwrap();
    let (nest_holding, nest_revoker) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(reserve_supply, &MAINTENANCE_NEST),
            original.range,
            Fast,
        )
        .unwrap();
    let nest_handle = transfer_reserve_to_cage(
        &owner.reserve_issuer(),
        nest_holding,
        &space,
        nest_receive,
        Fast,
    )
    .unwrap();
    assert_eq!(
        prepare_flat_maintenance(
            (CageSource::from_owner(&space), nest_handle),
            flat,
            held,
            CareMode::ReadWrite,
            successor.reference(),
            &DATA_MAINTENANCE,
            Fast,
        ),
        Err(MaintenanceError::Source(SourceError::Cage(
            cage::Error::TypeMismatch
        ))),
    );
    let next_receive = space.reserve().unwrap();
    assert_eq!(
        share_reserve_to_cage(
            &owner.reserve_issuer(),
            (CageSource::from_owner(&space), handle),
            &space,
            next_receive,
            Fast
        ),
        Err(DeliveryError::Source(SourceError::Cage(
            cage::Error::TypeMismatch
        )))
    );
    assert_eq!(space.receipts().result(next_receive), Ok(None));
    let empty = space.reserve().unwrap();
    let stale =
        ReserveDelivery::prepare((CageSource::from_owner(&space), nest_handle), &space, empty)
            .unwrap();
    let moved = transfer_reserve_to_cage(
        &owner.reserve_issuer(),
        (CageSource::from_owner(&space), nest_handle),
        &space,
        next_receive,
        Fast,
    )
    .unwrap();
    assert_eq!(
        stale.transfer(&owner.reserve_issuer(), Fast),
        Err(DeliveryError::Source(SourceError::Cage(
            cage::Error::StaleHandle
        ))),
    );
    assert_eq!(space.receipts().result(empty), Ok(None));
    assert_eq!(space.receipts().result(nest_receive), Ok(Some(nest_handle)));
    assert_eq!(space.receipts().result(next_receive), Ok(Some(moved)));
    let releasing =
        ReserveDelivery::prepare((CageSource::from_owner(&space), moved), &space, empty).unwrap();
    CageSource::from_owner(&space).release(moved, Fast).unwrap();
    assert_eq!(
        releasing.transfer(&owner.reserve_issuer(), Fast),
        Err(DeliveryError::Source(SourceError::Cage(
            cage::Error::StaleHandle
        )))
    );
    assert_eq!(space.receipts().result(empty), Ok(None));
    space.receipts().cancel(empty).unwrap();
    space.receipts().forget(empty).unwrap();
    space.receipts().forget(nest_receive).unwrap();
    space.receipts().forget(next_receive).unwrap();
    reserve_authority::root(owner, reserve_supply, nest_revoker.pend_id())
        .reclaim(Fast)
        .unwrap();
    let source = (CageSource::from_owner(&space), handle);
    assert_eq!(
        prepare_flat_maintenance(
            source,
            flat,
            held,
            CareMode::ReadWrite,
            current.reference(),
            &DATA_MAINTENANCE,
            Fast,
        ),
        Err(MaintenanceError::Flat(hold::Error::Scope)),
    );
    let ticket = prepare_flat_maintenance(
        source,
        flat,
        held,
        CareMode::ReadWrite,
        successor.reference(),
        &DATA_MAINTENANCE,
        Fast,
    )
    .unwrap();
    assert_eq!(
        begin_flat_maintenance(source, flat, held, ticket, Fast),
        Err(MaintenanceError::Flat(hold::Error::Conflict))
    );
    flat.accept_maintenance(held, ticket, successor, Fast)
        .unwrap();
    let round = begin_flat_maintenance(source, flat, held, ticket, Fast).unwrap();
    assert_eq!(
        FIRST_ACCESS.prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ
            ),
            Fast
        ),
        Err(material::Error::Shut)
    );
    assert_eq!(
        owner.begin_protect(
            projected_view,
            original.revision(),
            Rights::READ_WRITE,
            Some((&SECOND_ACCESS, write)),
            Fast,
        ),
        Err(mapping::Error::Cell(material::Error::Shut))
    );
    assert_eq!(owner.nest().observe_view(projected_view), Ok(original));
    assert_eq!(SECOND_ACCESS.observe(), Ok(Some(write)));
    flat.takeover_maintenance(held, round, ticket, successor, Fast)
        .unwrap();
    assert_eq!(
        flat.takeover_maintenance(held, round, ticket, successor, Fast),
        Err(hold::Error::Scope)
    );
    original_revoker.revoke().unwrap();
    source.0.release(handle, Fast).unwrap();
    space.receipts().forget(receive).unwrap();
    space.begin_close().unwrap();
    for _ in 0..8 {
        assert_eq!(space.advance_close(Fast), Ok(CloseProgress::Pending));
    }
    assert_eq!(space.advance_close(Fast), Ok(CloseProgress::Retired));
    release_maintenance_chain(flat_supply, publication, current_chain);

    // Both receivers refer to the one persisted drain cursor.
    let mut cursor = flat.maintenance_accesses(held, round, Fast).unwrap();
    let mut resumed = flat.maintenance_accesses(held, round, Fast).unwrap();
    let mut handed = false;
    for work in [&mut cursor, &mut resumed] {
        match work.advance(Fast).unwrap() {
            grip::Step::Found((found, access)) => {
                assert_eq!(found, projected_view.consumer());
                assert_eq!(access, original.access());
                owner
                    .nest()
                    .locate(owner.id())
                    .accept_closed_access(work, found, access, Fast)
                    .unwrap();
                handed = true;
            }
            grip::Step::More => {}
            grip::Step::End => panic!("both original uses must be examined"),
        }
    }
    assert!(handed);
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    assert_eq!(SECOND_ACCESS.observe(), Ok(None));
    assert_eq!(
        owner.nest().observe_view(projected_view).unwrap().phase(),
        ViewPhase::Removing
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Draining { next: 2 })
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Draining { next: 2 })
    );
    // One native leaf is already gone. The whole original address range
    // still belongs to this retiring standalone Memo.
    assert_eq!(
        owner.reserve_span(original.range),
        Err(mapping::Error::Conflict)
    );
    assert_eq!(
        unsafe { owner.advance_view(projected_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner.nest().observe_view(projected_view),
        Err(mapping::Error::Gone)
    );
    assert_eq!(unsafe { descriptor(tables[0], address.get()) }, 0);
    assert_eq!(unsafe { descriptor(tables[1], last) }, 0);

    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        flat.open_maintained(held, round, None, ticket, successor, Fast),
        Err(hold::Error::Cell(material::Error::Access))
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    assert_eq!(flat.inspect(held.start), Ok(Some(before)));
    let after = unsafe {
        check_copy_and_zero(
            flat,
            held,
            round,
            ticket,
            successor,
            bytes,
            object,
            staging_flat,
            target_grants,
            allowance,
            staging,
            mapped,
            supply,
            flat_supply,
        )
    };
    flat.open_maintained(held, round, Some(after), ticket, successor, Fast)
        .unwrap();
    let receipt = CareReceipt {
        held,
        round,
        after: Some(after),
        result: CareResult::Opened,
        taken_over: true,
    };
    assert_eq!(ticket.observe(), Ok(CareRequestState::Done(receipt)));
    ticket.acknowledge(receipt).unwrap();
    release_maintenance_chain(flat_supply, publication, successor_chain);
    assert_eq!(cursor.advance(Fast), Err(material::Error::Scope));
    assert_eq!(resumed.advance(Fast), Err(material::Error::Scope));
    let read = FIRST_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ,
            ),
            Fast,
        )
        .unwrap();
    let next_write = SECOND_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    assert_ne!(read, original.access());
    assert_ne!(next_write, write);
    // Same physical instance, same logical Slot, different Memo
    // and Access identities; no new allocator material was needed.
    let next = unsafe {
        owner.map(
            original.placement,
            InternalAddress::new(address.get()),
            &FIRST_ACCESS,
            read,
            Fast,
        )
    }
    .unwrap();
    assert_ne!(next, mapped_view);
    assert_eq!(
        unsafe { owner.advance_view(next, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_view(next, Fast) },
        Ok(ViewProgress::Active)
    );
    assert_eq!(flat.inspect(held.start), Ok(Some(before)));
    assert_eq!(load(address.get()), 0);
    assert_eq!(load(address.get() + 8), 0x1234);
    assert_eq!(load(address.get() + 16), 0x5678);
    assert_eq!(load(last), 0xabcd);
    metal::boot::treaty::write(
        "PASS cell-maintenance drain=1 sync=1 reopen=1 retained-holding=1 stale-round=1 zero=1 bounded=1 after=1 copy=1 staging=1 takeover=1 receipts=1 delete=1 cage-depth=4 successor-depth=4\n",
    );
    (next, read, next_write)
}

fn release_maintenance_chain(
    supply: &'static PendPool<FlatPermit>,
    publication: &Published<hold::FlatObject<()>>,
    chain: [HoldingAccess<FlatPermit>; 4],
) {
    for holding in chain[1..].iter().rev() {
        holding.release().unwrap();
        let mut cursor = pend::RecordCursor::default();
        let original = loop {
            match supply.discover_child(&mut cursor, 64).unwrap() {
                pend::RecordDiscovery::Found(record) if record.pend_id() == holding.pend_id() => {
                    break record;
                }
                pend::RecordDiscovery::Found(_) | pend::RecordDiscovery::More => {}
                pend::RecordDiscovery::End => panic!("missing original Flat child"),
            }
        };
        original.reclaim(Fast).unwrap();
    }
    chain[0].release().unwrap();
    flat_authority::root(supply, publication, chain[0].pend_id())
        .reclaim(Fast)
        .unwrap();
}

/// Save real bytes to an independently allocated staging Cell, clear
/// their original location and restore to a different offset. Each side
/// has its own round, grant, exception and visibility boundary.
#[inline(never)]
unsafe fn check_copy_and_zero(
    flat: &Flat,
    held: HeldAt,
    round: CareId,
    ticket: CareRequestId,
    control: HoldingAccess<FlatPermit>,
    bytes: ByteRange,
    object: &Published<CellObject>,
    staging_fixture: &StagingFlat,
    target_grants: OrdinaryGrants,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
) -> grip::Id {
    let StagingFlat {
        slot: flat_slot,
        flat: staging_flat,
        issuer: staging_issuer,
        delete: staging_delete,
        hold: staging_hold,
        ..
    } = staging_fixture;
    let staging_delete = *staging_delete;
    assert_eq!(physical.length(), ByteLength::new(4096));
    let balance = allowance.balance().unwrap();
    metal::boot::treaty::write("BEGIN maintenance staging publication\n");
    let slot: &'static CellStorage = unsafe {
        (&mut *(&raw mut STAGING_CELL))
            .write(CellStorage::for_general(&mut *(&raw mut STAGING_ACCESSES)).unwrap())
    };
    let (stage_home, stage_object, staging, allocation) = unsafe {
        publish_shared(
            allowance,
            physical,
            mapped,
            slot,
            &STAGING_SPENDING,
            &STAGING_ALLOCATION,
            &STAGING_HOME,
            &STAGING_OBJECT,
            &STAGING_RETURN,
        )
    };
    let staging_held = hold(
        staging_flat,
        PageOffset::new(0),
        &stage_object,
        staging,
        *staging_hold,
    )
    .unwrap();
    let stage_range = staging_flat
        .inspect(staging_held.start)
        .unwrap()
        .unwrap()
        .range;
    let (old_permit, _) = staging_issuer
        .issue(
            staging_flat,
            RootSupply::new(flat_supply, &STAGING_OLD_PERMIT),
            stage_range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    let (stage_control, _) = staging_issuer
        .issue(
            staging_flat,
            RootSupply::new(flat_supply, &STAGING_CONTROL),
            stage_range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    let (stage_successor, _) = staging_issuer
        .issue(
            staging_flat,
            RootSupply::new(flat_supply, &STAGING_SUCCESSOR),
            stage_range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    let stage_ticket = staging_flat
        .prepare_maintenance(
            staging_held,
            CareMode::ReadWrite,
            stage_control,
            stage_successor.reference(),
            &STAGING_MAINTENANCE,
            Fast,
        )
        .unwrap();
    staging_flat
        .accept_maintenance(staging_held, stage_ticket, stage_successor, Fast)
        .unwrap();
    let stage_round = staging_flat
        .begin_maintenance(staging_held, stage_ticket, stage_control, Fast)
        .unwrap();
    assert_eq!(
        unsafe { staging_flat.advance_maintenance(staging_held, stage_round, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { staging_flat.advance_maintenance(staging_held, stage_round, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
    let restored = unsafe {
        check_effects(
            flat,
            held,
            round,
            ticket,
            control,
            bytes,
            object,
            staging_flat,
            staging_held,
            stage_round,
            stage_ticket,
            stage_control,
            &stage_object,
            supply,
        )
    };

    assert_eq!(
        staging_flat.release_maintained(
            staging_held,
            stage_round,
            Some(restored[0]),
            stage_ticket,
            stage_control,
            stage_control,
            &WRONG_RETURN,
            Fast,
        ),
        Err(hold::Error::Scope)
    );
    staging_flat.begin_delete(staging_delete, Fast).unwrap();
    stage_control.release().unwrap();
    stage_successor.release().unwrap();
    let (home, position) = flat_home::supply!(8);
    let (closing_flat, closing) = RIGHT_RETIREMENT.resume().unwrap().unwrap();
    assert_eq!(closing_flat.id(), staging_flat.id());
    assert_eq!(closing_flat.phase(), Ok(FlatPhase::Retiring));
    assert_eq!(
        closing_flat.advance_retirement(closing, Fast),
        Ok(hold::RetirementProgress::OriginalReturn(staging))
    );
    assert_eq!(staging_flat.phase(), Ok(FlatPhase::Retiring));
    assert_eq!(
        flat_slot
            .publish_supervised(
                home.directory(),
                position,
                PageCount::new(8),
                PageSize::new(4096).unwrap(),
                &REISSUE_RETIREMENT,
                Fast,
            )
            .err(),
        Some(hold::Error::Conflict)
    );
    assert_eq!(
        closing_flat.advance_retirement(closing, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    assert!(RIGHT_RETIREMENT.resume().unwrap().is_none());
    flat_authority::root(
        flat_supply,
        &staging_fixture.publication,
        stage_control.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
    flat_authority::root(
        flat_supply,
        &staging_fixture.publication,
        stage_successor.pend_id(),
    )
    .reclaim(Fast)
    .unwrap();
    assert_eq!(staging_flat.phase(), Ok(FlatPhase::Retired));
    assert_eq!(STAGING_RETURN.observe(), Ok(Some(staging)));
    assert_eq!(staging_delete.receiver().observe(), Ok(None));
    retire_placed(
        &stage_home,
        &stage_object,
        &STAGING_OBJECT,
        &STAGING_RETURN,
        staging,
    );
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        balance.occupied().get() + physical.length().get(),
    );
    let stage_result = CareReceipt {
        held: staging_held,
        round: stage_round,
        after: Some(restored[0]),
        result: CareResult::Released,
        taken_over: false,
    };
    assert_eq!(
        stage_ticket.observe(),
        Ok(CareRequestState::Done(stage_result))
    );
    unsafe {
        check_flat_reuse(
            staging_fixture,
            staging_held,
            old_permit,
            staging,
            allocation,
            slot,
            flat,
            target_grants,
            allowance,
            physical,
            mapped,
            flat_supply,
        )
    };
    assert_eq!(
        stage_ticket.observe(),
        Ok(CareRequestState::Done(stage_result))
    );
    stage_ticket.acknowledge(stage_result).unwrap();
    assert_eq!(allowance.balance(), Ok(balance));
    restored[1]
}

// The actual effects finish before the staging Flat and its material enter
// the independent retirement and reuse scenarios.
#[inline(never)]
unsafe fn check_effects(
    flat: &Flat,
    held: HeldAt,
    round: CareId,
    ticket: CareRequestId,
    control: HoldingAccess<FlatPermit>,
    bytes: ByteRange,
    object: &Published<CellObject>,
    staging_flat: &Flat,
    staging_held: HeldAt,
    stage_round: CareId,
    stage_ticket: CareRequestId,
    stage_control: HoldingAccess<FlatPermit>,
    stage_object: &Published<CellObject>,
    supply: &'static PendPool<CellPermit>,
) -> [grip::Id; 2] {
    let copy = &MAINTENANCE_COPY;
    let source_range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(8)).unwrap();
    let stage_bytes = ByteRange::new(ByteOffset::new(32), ByteOffset::new(40)).unwrap();
    let (source_authority, _) = object
        .issue_access(
            RootSupply::new(supply, &DATA_EFFECT),
            source_range,
            copy.access_request(round, Rights::READ),
            Fast,
        )
        .unwrap();
    let (stage_authority, _) = stage_object
        .issue_access(
            RootSupply::new(supply, &STAGING_EFFECT),
            stage_bytes,
            copy.access_request(stage_round, Rights::WRITE),
            Fast,
        )
        .unwrap();
    let mut source = CareSlice {
        held,
        round,
        after: None,
        control,
        authority: source_authority,
        range: source_range,
    };
    let mut destination = CareSlice {
        held: staging_held,
        round: stage_round,
        after: None,
        control: stage_control,
        authority: stage_authority,
        range: stage_bytes,
    };
    metal::boot::treaty::write("PASS maintenance staging publication\n");
    assert_eq!(
        copy.prepare(flat, source, flat, source, Fast),
        Err(hold::Error::Scope)
    );
    let wrong = CareSlice {
        range: ByteRange::new(ByteOffset::new(32), ByteOffset::new(41)).unwrap(),
        ..destination
    };
    assert_eq!(
        copy.prepare(flat, source, staging_flat, wrong, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(copy.observe(), Ok(None));
    assert_eq!(
        flat.maintenance_phase(held, round, Fast),
        Ok(CarePhase::Quiescent { after: None })
    );
    assert_eq!(
        staging_flat.maintenance_phase(staging_held, stage_round, Fast),
        Ok(CarePhase::Quiescent { after: None })
    );

    let canceled = copy
        .prepare(flat, source, staging_flat, destination, Fast)
        .unwrap();
    assert_eq!(unsafe { copy.copy(canceled) }, Err(hold::Error::Conflict));
    let CareReceiver::Copy(recovered) = flat
        .maintenance_receiver(held, round, canceled[0], Fast)
        .unwrap()
    else {
        panic!("original prepared copy receiver must remain discoverable");
    };
    recovered
        .cancel(flat, staging_flat, canceled, Fast)
        .unwrap();
    assert_eq!(copy.observe(), Ok(None));
    assert_eq!(copy.receipt(canceled), Ok(Some(CareOutcome::Cancelled)));
    copy.acknowledge(canceled).unwrap();
    source.after = Some(canceled[0]);
    destination.after = Some(canceled[1]);
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent {
            after: source.after
        })
    );
    assert_eq!(
        unsafe { staging_flat.advance_maintenance(staging_held, stage_round, Fast) },
        Ok(CarePhase::Quiescent {
            after: destination.after
        })
    );

    let saved = copy
        .prepare(flat, source, staging_flat, destination, Fast)
        .unwrap();
    assert_ne!(saved[0], canceled[0]);
    assert_ne!(saved[1], canceled[1]);
    assert_eq!(copy.observe(), Ok(Some(saved)));
    assert_eq!(copy.acknowledge(canceled), Err(hold::Error::Scope));
    assert_eq!(
        copy.accept(
            flat,
            staging_flat,
            [saved[1], saved[0]],
            [source.control, destination.control],
            Fast
        ),
        Err(hold::Error::Scope)
    );
    copy.accept(
        flat,
        staging_flat,
        saved,
        [source.control, destination.control],
        Fast,
    )
    .unwrap();
    assert_eq!(
        copy.finish(flat, staging_flat, saved, Fast),
        Err(hold::Error::Conflict)
    );
    assert_eq!(
        copy.cancel(flat, staging_flat, saved, Fast),
        Err(hold::Error::Conflict)
    );
    assert_eq!(
        flat.open_maintained(held, round, source.after, ticket, control, Fast),
        Err(hold::Error::Conflict)
    );
    assert_eq!(
        staging_flat.open_maintained(
            staging_held,
            stage_round,
            destination.after,
            stage_ticket,
            stage_control,
            Fast,
        ),
        Err(hold::Error::Conflict)
    );
    assert_eq!(ticket.observe(), Ok(CareRequestState::Active(round)));
    assert_eq!(
        stage_ticket.observe(),
        Ok(CareRequestState::Active(stage_round))
    );
    // Both accepted sides have the same receiver. Neither the peer's
    // original key nor a previous use of this slot names the current side.
    for wrong in [saved[1], canceled[0]] {
        assert_eq!(
            flat.maintenance_receiver(held, round, wrong, Fast).err(),
            Some(hold::Error::Cell(material::Error::Scope))
        );
    }
    assert!(flat.maintenance_receiver(held, round, saved[0], Fast) == Ok(CareReceiver::Copy(copy)));
    let CareReceiver::Copy(recovered) = staging_flat
        .maintenance_receiver(staging_held, stage_round, saved[1], Fast)
        .unwrap()
    else {
        panic!("the second Cell must also discover the accepted copy receiver");
    };
    unsafe { recovered.copy(saved) }.unwrap();
    unsafe { recovered.copy(saved) }.unwrap();
    recovered.finish(flat, staging_flat, saved, Fast).unwrap();
    assert_eq!(copy.observe(), Ok(None));
    assert_eq!(copy.receipt(saved), Ok(Some(CareOutcome::Completed)));
    copy.acknowledge(saved).unwrap();
    source.after = Some(saved[0]);
    destination.after = Some(saved[1]);
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent {
            after: source.after
        })
    );
    assert_eq!(
        unsafe { staging_flat.advance_maintenance(staging_held, stage_round, Fast) },
        Ok(CarePhase::Quiescent {
            after: destination.after
        })
    );

    // Keep the original zero regression and the stage's accepted content.
    source_authority.release().unwrap();
    cell_authority::root(supply, object, source_authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    stage_authority.release().unwrap();
    cell_authority::root(supply, stage_object, stage_authority.pend_id())
        .reclaim(Fast)
        .unwrap();

    let zero = &MAINTENANCE_ZERO;
    let (zero_authority, _) = object
        .issue_access(
            RootSupply::new(supply, &DATA_EFFECT),
            source_range,
            zero.access_request(round),
            Fast,
        )
        .unwrap();
    let zero_slice = CareSlice {
        authority: zero_authority,
        ..source
    };
    assert_eq!(
        zero.prepare(
            flat,
            CareSlice {
                range: bytes,
                ..zero_slice
            },
            Fast
        ),
        Err(hold::Error::Cell(material::Error::Scope))
    );
    let cleared = zero.prepare(flat, zero_slice, Fast).unwrap();
    zero.accept(flat, held, round, cleared, control, Fast)
        .unwrap();
    unsafe { zero.clear(cleared) }.unwrap();
    zero.finish(flat, held, round, cleared, Fast).unwrap();
    assert_eq!(zero.receipt(cleared), Ok(Some(CareOutcome::Completed)));
    zero.acknowledge(cleared).unwrap();
    assert_eq!(
        flat.open_maintained(held, round, Some(cleared), ticket, control, Fast),
        Err(hold::Error::Cell(material::Error::Access))
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent {
            after: Some(cleared)
        })
    );
    assert_eq!(
        flat.open_maintained(held, round, source.after, ticket, control, Fast),
        Err(hold::Error::Cell(material::Error::Access))
    );

    zero_authority.release().unwrap();
    cell_authority::root(supply, object, zero_authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    let restore_range = ByteRange::new(ByteOffset::new(16), ByteOffset::new(24)).unwrap();
    let (restore_authority, _) = object
        .issue_access(
            RootSupply::new(supply, &DATA_EFFECT),
            restore_range,
            copy.access_request(round, Rights::WRITE),
            Fast,
        )
        .unwrap();
    let (read_authority, _) = stage_object
        .issue_access(
            RootSupply::new(supply, &STAGING_EFFECT),
            stage_bytes,
            copy.access_request(stage_round, Rights::READ),
            Fast,
        )
        .unwrap();
    source.after = Some(cleared);
    source.range = restore_range;
    source.authority = restore_authority;
    destination.authority = read_authority;
    let restored = copy
        .prepare(staging_flat, destination, flat, source, Fast)
        .unwrap();
    copy.accept(
        staging_flat,
        flat,
        restored,
        [destination.control, source.control],
        Fast,
    )
    .unwrap();
    unsafe { copy.copy(restored) }.unwrap();
    copy.finish(staging_flat, flat, restored, Fast).unwrap();
    assert_eq!(copy.receipt(restored), Ok(Some(CareOutcome::Completed)));
    copy.acknowledge(restored).unwrap();
    assert_eq!(
        unsafe { staging_flat.advance_maintenance(staging_held, stage_round, Fast) },
        Ok(CarePhase::Quiescent {
            after: Some(restored[0])
        })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent {
            after: Some(restored[1])
        })
    );

    restore_authority.release().unwrap();
    cell_authority::root(supply, object, restore_authority.pend_id())
        .reclaim(Fast)
        .unwrap();
    read_authority.release().unwrap();
    cell_authority::root(supply, stage_object, read_authority.pend_id())
        .reclaim(Fast)
        .unwrap();

    restored
}

/// Republish the same range after handing off the original Slot. Its close record
/// still owns the pending physical refund.
#[inline(never)]
unsafe fn check_flat_reuse(
    original: &StagingFlat,
    old_held: HeldAt,
    old_permit: HoldingAccess<FlatPermit>,
    old_cell: CellId,
    old_allocation: AllocationId,
    slot: &'static CellStorage,
    target: &Flat,
    target_grants: OrdinaryGrants,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    flat_supply: &'static PendPool<FlatPermit>,
) {
    let original_closed = original.delete.receipt().unwrap().unwrap();
    assert_eq!(original_closed.flat(), old_held.flat());
    let (home, position) = flat_home::supply!(8);
    let (flat, issuer, publication, delete) = original
        .slot
        .publish_supervised(
            home.directory(),
            position,
            PageCount::new(8),
            PageSize::new(4096).unwrap(),
            &REISSUE_RETIREMENT,
            Fast,
        )
        .unwrap();
    assert_ne!(flat.id(), old_held.flat());
    assert_eq!(original.flat.phase(), Err(hold::Error::Gone));
    assert_eq!(flat.inspect(old_held.start), Ok(None));
    assert_eq!(original.delete.receipt(), Ok(Some(original_closed)));

    let original_return = &STAGING_RETURN;
    assert_eq!(original_return.observe(), Ok(Some(old_cell)));
    assert_eq!(original.delete.receiver().observe(), Ok(None));
    original.delete.acknowledge(original_closed, Fast).unwrap();
    assert_eq!(original.delete.receipt(), Err(hold::Error::Gone));
    assert_eq!(original_return.observe(), Ok(Some(old_cell)));
    let charged = allowance.balance().unwrap().occupied().get();
    let mut retired = None;
    unsafe { original_return.retire(old_cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.take().unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.take().unwrap();
    let returned = receipt.finish(Fast).unwrap();
    assert_eq!(returned.allocation, old_allocation);
    assert_eq!(returned.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(original_return.observe(), Ok(None));
    let balance = allowance.balance().unwrap();
    assert_eq!(balance.occupied().get() + physical.length().get(), charged);

    let (cell_home, object, cell, allocation) = unsafe {
        publish_shared(
            allowance,
            physical,
            mapped,
            slot,
            &REISSUE_SPENDING,
            &REISSUE_ALLOCATION,
            &STAGING_HOME,
            &STAGING_OBJECT,
            &STAGING_RETURN,
        )
    };
    assert_ne!(cell, old_cell);
    assert_ne!(allocation, old_allocation);
    let window = PageRange::new(PageOffset::new(0), PageOffset::new(8)).unwrap();
    let new_grant = ordinary_grant(
        &flat,
        &issuer,
        flat_supply,
        &REISSUE_HOLD,
        window,
        FlatRight::Hold,
    );
    assert_eq!(
        hold(&flat, old_held.start, &object, cell, original.hold),
        Err(hold::Error::Scope)
    );
    let held = hold(&flat, old_held.start, &object, cell, new_grant).unwrap();
    original.hold.release().unwrap();
    flat_authority::root(flat_supply, &original.publication, original.hold.pend_id())
        .reclaim(Fast)
        .unwrap();
    new_grant.release().unwrap();
    flat_authority::root(flat_supply, &publication, new_grant.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_ne!(held, old_held);
    let observed = flat.inspect(held.start).unwrap().unwrap();
    assert_eq!(observed.held, held);
    assert_eq!(observed.cell, cell);
    assert_eq!(observed.physical, physical);
    let release_grant = ordinary_grant(
        &flat,
        &issuer,
        flat_supply,
        &REISSUE_RELEASE,
        window,
        FlatRight::Release,
    );
    assert_eq!(
        release(&flat, old_held, old_cell, release_grant, &STAGING_RETURN),
        Err(hold::Error::Scope)
    );
    release_grant.release().unwrap();
    flat_authority::root(flat_supply, &publication, release_grant.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(
        flat.begin_delete(original.delete, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(flat.phase(), Ok(FlatPhase::Living));
    assert_eq!(
        original
            .issuer
            .issue(
                &flat,
                RootSupply::new(flat_supply, &STAGING_CONTROL),
                observed.range,
                FlatRight::Maintain,
                Fast
            )
            .err(),
        Some(hold::Error::Scope)
    );
    let (control, _) = issuer
        .issue(
            &flat,
            RootSupply::new(flat_supply, &STAGING_CONTROL),
            observed.range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    let (successor, _) = issuer
        .issue(
            &flat,
            RootSupply::new(flat_supply, &STAGING_SUCCESSOR),
            observed.range,
            FlatRight::Maintain,
            Fast,
        )
        .unwrap();
    assert_eq!(
        flat.prepare_maintenance(
            held,
            CareMode::ReadOnly,
            old_permit,
            successor.reference(),
            &REISSUE_MAINTENANCE,
            Fast,
        ),
        Err(hold::Error::Scope)
    );
    let ticket = flat
        .prepare_maintenance(
            held,
            CareMode::ReadOnly,
            control,
            successor.reference(),
            &REISSUE_MAINTENANCE,
            Fast,
        )
        .unwrap();
    limen_server::basis::care::cancel_maintenance_offer(ticket, control).unwrap();
    old_permit.release().unwrap();
    flat_authority::root(flat_supply, &original.publication, old_permit.pend_id())
        .reclaim(Fast)
        .unwrap();
    retire_flat(&original.home, original.position, &original.publication);
    control.release().unwrap();
    flat_authority::root(flat_supply, &publication, control.pend_id())
        .reclaim(Fast)
        .unwrap();
    successor.release().unwrap();
    flat_authority::root(flat_supply, &publication, successor.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(flat.inspect(held.start), Ok(Some(observed)));
    assert_eq!(WRONG_RETURN.observe(), Ok(None));
    assert_eq!(STAGING_RETURN.reservation(), Ok(Some(cell)));
    assert_eq!(original.delete.receipt(), Err(hold::Error::Gone));
    assert_eq!(flat.phase(), Ok(FlatPhase::Living));

    // Shutting prohibits new holdings, but an existing ordinary Cell
    // may still move to an Open Flat. Its physical charge follows it.
    let transfer_grant = ordinary_grant(
        &flat,
        &issuer,
        flat_supply,
        &REISSUE_TRANSFER,
        window,
        FlatRight::Transfer,
    );
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(flat.phase(), Ok(FlatPhase::Retiring));
    let moved = transfer(
        &flat,
        held,
        target,
        PageOffset::new(0),
        transfer_grant,
        target_grants.hold,
    )
    .unwrap();
    transfer_grant.release().unwrap();
    flat_authority::root(flat_supply, &publication, transfer_grant.pend_id())
        .reclaim(Fast)
        .unwrap();
    assert_eq!(flat.inspect(held.start), Ok(None));
    assert_eq!(target.inspect(moved.start).unwrap().unwrap().cell, cell);
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    let closed = delete.receipt().unwrap().unwrap();
    assert_eq!(closed.flat(), flat.id());
    delete.acknowledge(closed, Fast).unwrap();
    retire_flat(&home, position, &publication);
    assert_eq!(flat.phase(), Ok(FlatPhase::Retired));
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        balance.occupied().get() + physical.length().get(),
    );
    retire_placed(&cell_home, &object, &STAGING_OBJECT, &STAGING_RETURN, cell);
    release(target, moved, cell, target_grants.release, &STAGING_RETURN).unwrap();
    assert_eq!(STAGING_RETURN.observe(), Ok(Some(cell)));
    let mut retired = None;
    unsafe { STAGING_RETURN.retire(cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.take().unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.take().unwrap();
    let returned = receipt.finish(Fast).unwrap();
    assert_eq!(returned.allocation, allocation);
    assert_eq!(returned.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(balance));
    metal::boot::treaty::write(
        "PASS flat-generation reuse=1 stale-binding=1 stale-holding=1 stale-permit=1 close-receipt=1 transfer-out=1 refund=1\n",
    );
}

/// Widen the exact narrowed revision only by accepting a new full-range
/// read/write preparation. Return another ordinary RO preparation so the
/// original shared lifecycle still exercises conflict and capacity.
#[inline(never)]
unsafe fn check_expansion(
    owner: &mut Custody<'_, '_>,
    authority: HoldingAccess<CellPermit>,
    bytes: ByteRange,
    mapped_view: ViewId,
    second: grip::Id,
    tables: [Table; 2],
    address: u64,
) -> grip::Id {
    let projected_view = mapped_view;
    let before = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(before.rights, Rights::READ);
    assert_eq!(
        owner.begin_protect(
            projected_view,
            before.revision(),
            Rights::READ_WRITE,
            None,
            Fast
        ),
        Err(mapping::Error::Scope)
    );
    assert_eq!(
        owner.begin_protect(
            projected_view,
            before.revision(),
            Rights::READ_WRITE,
            Some((&SECOND_ACCESS, second)),
            Fast,
        ),
        Err(mapping::Error::Scope)
    );
    assert_eq!(SECOND_ACCESS.observe(), Ok(Some(second)));
    SECOND_ACCESS.cancel(second, Fast).unwrap();

    let short = ByteRange::new(bytes.start(), ByteOffset::new(4096)).unwrap();
    let wrong = SECOND_ACCESS
        .prepare(
            authority,
            short,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    assert_eq!(
        owner.begin_protect(
            projected_view,
            before.revision(),
            Rights::READ_WRITE,
            Some((&SECOND_ACCESS, wrong)),
            Fast,
        ),
        Err(mapping::Error::Cell(material::Error::Scope))
    );
    assert_eq!(owner.nest().observe_view(projected_view), Ok(before));
    SECOND_ACCESS.cancel(wrong, Fast).unwrap();

    let new = SECOND_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            Fast,
        )
        .unwrap();
    static RESULT: mapping::ProtectCompletion = mapping::ProtectCompletion::new();
    let ticket = owner
        .begin_protect_observed(
            projected_view,
            before.revision(),
            Rights::READ_WRITE,
            Some((&SECOND_ACCESS, new)),
            &RESULT,
            Fast,
        )
        .unwrap();
    assert_eq!(RESULT.observe(ticket), Ok(None));
    let revision = ticket.revision;
    assert_eq!(revision, before.revision() + 1);
    let pending = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(pending.phase(), ViewPhase::Protecting);
    assert_eq!(pending.revision(), before.revision());
    assert_eq!(pending.access(), before.access());
    assert_eq!(pending.target_access(), Some(new));
    assert_eq!(SECOND_ACCESS.observe(), Ok(None));
    for step in 0..4 {
        // Both accepted records occupy real Cell access slots until the
        // last target leaf and original joint revision commit settle.
        assert_eq!(
            FIRST_ACCESS.prepare(
                authority,
                bytes,
                material::grip::Spec::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ
                ),
                Fast
            ),
            Err(material::Error::Capacity)
        );
        let progress = unsafe { owner.advance_view(projected_view, Fast) }.unwrap();
        assert_eq!(
            progress,
            if step == 3 {
                ViewProgress::Active
            } else {
                ViewProgress::Pending
            }
        );
        if step == 1 {
            assert_eq!(unsafe { descriptor(tables[0], address) }, 0);
            assert_eq!(unsafe { descriptor(tables[1], address + 4096) }, 0);
        }
    }
    let applied = mapping::ProtectOutcome::Applied(ticket);
    assert_eq!(RESULT.observe(ticket), Ok(Some(applied)));
    RESULT.acknowledge(applied).unwrap();
    let after = owner.nest().observe_view(projected_view).unwrap();
    assert_eq!(after.phase(), ViewPhase::Active);
    assert_eq!(after.revision(), revision);
    assert_eq!(after.rights, Rights::READ_WRITE);
    assert_eq!(after.access(), new);
    assert_eq!(after.target(), None);
    assert_eq!(after.target_access(), None);
    // The original old slot is actually free, not just absent from an
    // observation. The new accepted use still occupies its own slot.
    let next = SECOND_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ,
            ),
            Fast,
        )
        .unwrap();
    assert_ne!(next, before.access());
    assert_eq!(
        FIRST_ACCESS.prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ
            ),
            Fast
        ),
        Err(material::Error::Capacity)
    );
    next
}

#[inline(never)]
unsafe fn check_expansion_retirement(
    owner: &mut Custody<'_, '_>,
    cell: CellId,
    authority: HoldingAccess<CellPermit>,
    bytes: ByteRange,
    span: mapping::SpanId,
    mut mapped_view: ViewId,
    tables: [Table; 2],
    address: u64,
) -> ViewId {
    static VIEW: mapping::ViewRetirement = mapping::ViewRetirement::new();
    static RECEIPT: mapping::MemoRetirement = mapping::MemoRetirement::new();
    let mut retired = None;
    let mut earlier = None;
    for steps in [1, 3] {
        let projected_view = mapped_view;
        let original = mapped_view;
        let before = owner.nest().observe_view(projected_view).unwrap();
        owner
            .nest()
            .observe_retirement(original.memo(), &RECEIPT, Fast)
            .unwrap();
        assert_eq!(RECEIPT.observe(original.memo()), Ok(None));
        owner
            .nest()
            .observe_view_retirement(projected_view, before.revision(), &VIEW, Fast)
            .unwrap();
        assert_eq!(VIEW.observe(projected_view), Ok(None));
        if let Some(earlier) = earlier {
            assert_eq!(RECEIPT.acknowledge(earlier), Err(mapping::Error::Gone));
        }
        let target = FIRST_ACCESS
            .prepare(
                authority,
                bytes,
                material::grip::Spec::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                Fast,
            )
            .unwrap();
        static RESULT: mapping::ProtectCompletion = mapping::ProtectCompletion::new();
        let ticket = owner
            .begin_protect_observed(
                projected_view,
                before.revision(),
                Rights::READ_WRITE,
                Some((&FIRST_ACCESS, target)),
                &RESULT,
                Fast,
            )
            .unwrap();
        assert_eq!(ticket.revision, before.revision() + 1);
        assert_eq!(RESULT.observe(ticket), Ok(None));
        for _ in 0..steps {
            assert_eq!(
                unsafe { owner.advance_view(projected_view, Fast) },
                Ok(ViewProgress::Pending)
            );
        }
        owner.nest().begin_unmap(mapped_view.memo()).unwrap();
        // Closing the Memo leaves K and R intact. The native step must
        // propagate closure before observe_view can do so on its own.
        let nest = owner.nest();
        let counts = || nest.memo_view_counts(mapped_view.memo());
        assert_eq!(counts(), Ok((1, 1)));
        assert_eq!(
            unsafe { owner.advance_view(projected_view, Fast) },
            Ok(ViewProgress::Pending)
        );
        assert_eq!(counts(), Ok((0, 1)));
        let closing = owner.nest().observe_view(projected_view).unwrap();
        assert_eq!(counts(), Ok((0, 1)));
        assert_eq!(RECEIPT.observe(original.memo()), Ok(None));
        assert_eq!(closing.phase(), ViewPhase::Removing);
        assert_eq!(closing.revision(), before.revision());
        assert_eq!(closing.access(), before.access());
        assert_eq!(
            closing.target(),
            Some((ticket.revision, Rights::READ_WRITE))
        );
        assert_eq!(closing.target_access(), Some(target));
        assert_eq!(
            SECOND_ACCESS.prepare(
                authority,
                bytes,
                material::grip::Spec::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ
                ),
                Fast
            ),
            Err(material::Error::Capacity)
        );
        assert_eq!(TRANSLATION_RETURN.reservation(), Ok(Some(cell)));
        assert_eq!(TRANSLATION_RETURN.observe(), Ok(None));
        assert_eq!(
            unsafe { TRANSLATION_RETURN.retire(cell, &mut retired, Fast) },
            Err(material::Error::Scope)
        );
        assert_eq!(
            unsafe { owner.advance_view(projected_view, Fast) },
            Ok(ViewProgress::Removed)
        );
        assert_eq!(
            owner.nest().observe_view(projected_view),
            Err(mapping::Error::Gone)
        );
        let result = mapping::MemoRetired {
            memo: original.memo(),
            placement: Some(span),
            range: before.range,
        };
        let view_result = VIEW.observe(projected_view).unwrap().unwrap();
        assert_eq!(view_result.view, projected_view);
        assert_eq!(view_result.observed_revision, before.revision());
        assert_eq!(view_result.revision(), before.revision());
        assert_eq!(view_result.target_revision(), Some(before.revision() + 1));
        assert_eq!(view_result.access(), before.access());
        assert_eq!(view_result.target_access(), Some(target));
        assert_eq!(RECEIPT.observe(original.memo()), Ok(Some(result)));
        assert_eq!(unsafe { descriptor(tables[0], address) }, 0);
        assert_eq!(unsafe { descriptor(tables[1], address + 4096) }, 0);
        // Both original access slots must be reclaimed. Occupy both
        // again before remapping the next ordinary read-only revision.
        let read = SECOND_ACCESS
            .prepare(
                authority,
                bytes,
                material::grip::Spec::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ,
                ),
                Fast,
            )
            .unwrap();
        let other = FIRST_ACCESS
            .prepare(
                authority,
                bytes,
                material::grip::Spec::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                Fast,
            )
            .unwrap();
        FIRST_ACCESS.cancel(other, Fast).unwrap();
        mapped_view = unsafe {
            owner.map(
                span,
                InternalAddress::new(address),
                &SECOND_ACCESS,
                read,
                Fast,
            )
        }
        .unwrap();
        assert_eq!(
            unsafe { owner.advance_view(mapped_view, Fast) },
            Ok(ViewProgress::Pending)
        );
        assert_eq!(
            unsafe { owner.advance_view(mapped_view, Fast) },
            Ok(ViewProgress::Active)
        );
        assert_ne!(mapped_view, original);
        assert_eq!(RECEIPT.observe(original.memo()), Ok(Some(result)));
        assert_eq!(
            RECEIPT.observe(mapped_view.memo()),
            Err(mapping::Error::Gone)
        );
        assert_eq!(VIEW.observe(projected_view), Ok(Some(view_result)));
        assert_eq!(VIEW.observe(mapped_view), Err(mapping::Error::Gone));
        RECEIPT.acknowledge(result).unwrap();
        assert_eq!(VIEW.observe(projected_view), Ok(Some(view_result)));
        VIEW.acknowledge(view_result).unwrap();
        assert_eq!(RECEIPT.observe(original.memo()), Err(mapping::Error::Gone));
        let withdrawn = mapping::ProtectOutcome::Withdrawn(ticket);
        assert_eq!(RESULT.observe(ticket), Ok(Some(withdrawn)));
        RESULT.acknowledge(withdrawn).unwrap();
        earlier = Some(result);
    }
    assert!(retired.is_none());
    metal::boot::treaty::write(
        "PASS mapping-retirement exact-revisions=1 old-accesses=2 reuse=1 acknowledge=1\n",
    );
    mapped_view
}

/// Retire the supplied empty forest while keeping its original root installed.
/// The same actual page-return pipeline must settle every leaf and ancestor,
/// without consuming a new allocation or the live parent's material.
#[inline(never)]
pub(super) unsafe fn check_pruning(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    address: u64,
    roots: &[Table],
    links: &[(Table, usize, Table)],
) {
    const PAGE: u64 = 4096;
    let original = allowance.balance().unwrap();
    let extent = range(address, address + 2 * PAGE);
    let span = owner
        .reserve_span(limen_server::basis::nest::logical_range(extent))
        .unwrap();
    let mut pruned = 0;
    for address in [address, address + PAGE] {
        let address = InternalAddress::new(address);
        // The actual native geometry bounds the number of ancestors.
        for _ in 0..5 {
            let balance = allowance.balance().unwrap();
            let Some(id) = (unsafe { owner.begin_prune(address, Fast) }).unwrap() else {
                break;
            };
            let (store, _) = roots
                .iter()
                .copied()
                .chain(links.iter().map(|&(_, _, child)| child))
                .find(|&(_, candidate)| candidate == id)
                .expect("only the original supplied forest is empty");
            assert_eq!(allowance.balance(), Ok(balance));
            assert!(store.material(id).is_ok());
            assert_eq!(read_private(store, id, 0, Fast), Err(TableError::State));
            assert_eq!(
                owner.missing_table(span, address, Fast),
                Err(mapping::Error::Table(TableError::State))
            );
            assert_eq!(
                unsafe { owner.begin_prune(address, Fast) },
                Err(mapping::Error::Table(TableError::State))
            );
            let mut retired = None;
            assert_eq!(
                unsafe { store.retire_private(id, &mut retired, Fast) },
                Err(TableError::State)
            );
            assert!(retired.is_none());

            // Break completion does not refund, and the page still cannot
            // become a private table or be retired by another consumer.
            assert_eq!(
                unsafe { owner.advance_prune(Fast) },
                Ok(TableProgress::Pending)
            );
            assert_eq!(allowance.balance(), Ok(balance));
            assert_eq!(read_private(store, id, 0, Fast), Err(TableError::State));
            let mut refunded = false;
            let mut complete = false;
            for _ in 0..5 {
                let progress = unsafe { owner.advance_prune(Fast) }.unwrap();
                let occupied = allowance.balance().unwrap().occupied().get();
                if occupied < balance.occupied().get() {
                    assert_eq!(occupied + PAGE, balance.occupied().get());
                    if !refunded {
                        assert_eq!(progress, TableProgress::Pending);
                        refunded = true;
                    }
                }
                if progress == TableProgress::Complete {
                    complete = true;
                    break;
                }
                assert_eq!(read_private(store, id, 0, Fast), Err(TableError::State));
                assert_eq!(
                    unsafe { store.retire_private(id, &mut retired, Fast) },
                    Err(TableError::State)
                );
                assert!(retired.is_none());
            }
            assert!(refunded && complete);
            assert!(store.material(id).is_err());
            assert_eq!(
                unsafe { owner.advance_prune(Fast) },
                Ok(TableProgress::Complete)
            );
            pruned += 1;
        }
    }
    assert_eq!(pruned, roots.len() + links.len());
    for address in [address, address + PAGE] {
        let address = InternalAddress::new(address);
        assert!(owner.missing_table(span, address, Fast).unwrap().is_some());
        assert_eq!(unsafe { owner.begin_prune(address, Fast) }, Ok(None));
    }
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    let balance = allowance.balance().unwrap();
    assert_eq!(
        original.occupied().get() - balance.occupied().get(),
        pruned as u64 * PAGE
    );
    metal::boot::treaty::write(
        "PASS online-pruning break=1 sync=1 original-return=1 cascade=1 live-root=1\n",
    );
}

#[path = "image.rs"]
pub(super) mod image;
