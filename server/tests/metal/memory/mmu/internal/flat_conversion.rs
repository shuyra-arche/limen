//! Physical conversion of a natively used ordinary Flat Holding.
#[path = "../../../../basis/flat/native_destination.rs"]
mod flat_home;
use limen_server::cross::custody::internal::Custody;

use core::mem::MaybeUninit;

use {
    limen_server::{
        basis::{
            cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
            cell::{
                CellObject, CellPermit, CellReturn, CellStorage, PrivateCell, Rights, UseReceiver,
                UseRequest, UseStorage,
            },
            flat::{
                self, CareRequest, ConversionReceipt, FlatConversion, FlatPermit, FlatRetirement,
                FlatRight, FlatStorage, HoldingOperation, HoldingRequest, HoldingResult, Phase,
                SlotStorage,
            },
            nest::{ViewPhase, ViewProgress},
            pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply, initial::InitialSpend},
        },
        utils::{
            allocator::treaty::{AllocationConstruction, AllocationId, Allowance},
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::{boot::treaty::write, memory::access::treaty::ram::MappedRange},
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{
        ByteLength, ByteOffset, ByteRange, InternalAddress, PageCount, PageSize, PhysicalRange,
    },
};

#[path = "../../../../basis/ordinary_ram/allocation.rs"]
mod allocation;
use super::{cell_authority, flat_authority, range, retire_flat};

const PAGE: u64 = 4096;
const WITNESSES: [u64; 2] = [0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210];

static SPENDING: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static CELL_HOME: CageStorage = CageStorage::new();
static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static CELL_RETURN: CellReturn = CellReturn::new();
static PHYSICAL_GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
static ACCESS: UseReceiver = UseReceiver::new();
static mut ACCESS_STORES: [UseStorage<1>; 4] = [const { UseStorage::new() }; 4];
static mut CELLS: [MaybeUninit<CellStorage>; 4] = [const { MaybeUninit::uninit() }; 4];
static mut HOLDINGS: SlotStorage<2> = SlotStorage::new();
static mut FLAT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
static RETIREMENT: FlatRetirement = FlatRetirement::new();
static HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
static HOLD_REQUEST: HoldingRequest = HoldingRequest::new();
static SELECT: HoldingSlot<FlatPermit> = HoldingSlot::new();
static SPLIT: HoldingSlot<FlatPermit> = HoldingSlot::new();
static MERGE: HoldingSlot<FlatPermit> = HoldingSlot::new();
static CONTROLS: [[HoldingSlot<FlatPermit>; 2]; 3] =
    [const { [const { HoldingSlot::new() }; 2] }; 3];
static MAINTENANCE: [CareRequest; 3] = [const { CareRequest::new() }; 3];
static FIRST_SPLIT: FlatConversion = FlatConversion::new();
static MERGED: FlatConversion = FlatConversion::new();
static SECOND_SPLIT: FlatConversion = FlatConversion::new();

#[path = "../../../../basis/flat/conversion_fixture.rs"]
mod fixture;
use fixture::{Control, begin_maintenance, cell_slots, converted, quiesce};

fn grant(
    flat: &flat::Flat,
    issuer: &flat::FlatIssuer,
    flat_supply: &'static PendPool<FlatPermit>,
    window: PageRange,
    role: FlatRight,
    slot: &'static HoldingSlot<FlatPermit>,
) -> Control {
    issuer
        .issue(flat, RootSupply::new(flat_supply, slot), window, role, Fast)
        .unwrap()
        .0
}

/// Retire the actual shared native access before recovering the local
/// disposition. A placed object would retain its original return duty and
/// would not become an input to private conversion.
#[inline(never)]
unsafe fn native_private(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellStorage,
    address: u64,
    load: &impl Fn(u64) -> u64,
    store: &impl Fn(u64, u64),
    supply: &'static PendPool<CellPermit>,
) -> (PrivateCell, AllocationId, HoldingAccess<CellPermit>) {
    let (material, spending, closing) =
        unsafe { allocation::allocate(allowance, physical, mapped, &SPENDING, &ALLOCATION) };
    let allocation = material.id();
    let private = slot.create_private(spending, material, Fast).ok().unwrap();
    let original = private.id();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let home = CELL_HOME.create().unwrap();
    let object = private
        .publish_in(home.directory(), &CELL_OBJECT, &CELL_RETURN, Fast)
        .ok()
        .unwrap();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let request = UseRequest::for_admitted(
        owner.context(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let (old, _) = object
        .issue_access(
            RootSupply::new(supply, &PHYSICAL_GRANT),
            bytes,
            request,
            Fast,
        )
        .unwrap();
    let access = ACCESS.prepare(old, bytes, request, Fast).unwrap();
    let span = owner
        .reserve_span(limen_server::basis::nest::logical_range(range(
            address,
            address + 2 * PAGE,
        )))
        .unwrap();
    let mapping =
        unsafe { owner.map(span, InternalAddress::new(address), &ACCESS, access, Fast) }.unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ViewProgress::Active)
    );
    for (index, witness) in WITNESSES.into_iter().enumerate() {
        let address = address + index as u64 * PAGE + 8;
        store(address, witness);
        assert_eq!(load(address), witness);
    }

    old.release().unwrap();
    assert!(
        cell_authority::root(supply, &object, old.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    object.revoke(Fast).unwrap();
    let mut removing = false;
    for _ in 0..32 {
        match object.advance(Fast).unwrap() {
            ObjectProgress::AwaitUse(sweep) => {
                owner
                    .nest()
                    .advance_revoke(owner.id(), &sweep, Fast)
                    .unwrap();
            }
            ObjectProgress::Pending => {}
            ObjectProgress::Detached => panic!("native use detached before withdrawal"),
        }
        if owner.nest().observe_view(mapping).unwrap().phase == ViewPhase::Removing {
            removing = true;
            break;
        }
    }
    assert!(removing);
    assert!(CELL_OBJECT.returned().unwrap().is_none());
    assert_eq!(CELL_RETURN.reservation(), Ok(Some(original)));
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert!(CELL_OBJECT.returned().unwrap().is_none());
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ViewProgress::Removed)
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    assert!((0..32).any(|_| match object.advance(Fast).unwrap() {
        ObjectProgress::AwaitUse(sweep) => {
            owner
                .nest()
                .advance_revoke(owner.id(), &sweep, Fast)
                .unwrap();
            false
        }
        ObjectProgress::Pending => false,
        ObjectProgress::Detached => true,
    }));
    let returned = CELL_OBJECT.returned().unwrap().unwrap();
    let private = returned.take().unwrap().into_private(Fast).ok().unwrap();
    assert_eq!(private.id(), original);
    cell_authority::root(supply, &object, old.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    assert_eq!(CELL_RETURN.reservation(), Ok(None));
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    (private, allocation, old)
}

/// The guest retains the real coherent identity mapping and owns all
/// independent accesses to this RAM. The prior test released this exact
/// two-page range and left its native table paths resident.
#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    address: u64,
    load: &impl Fn(u64) -> u64,
    store: &impl Fn(u64, u64),
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
) {
    write("BEGIN flat conversion\n");
    let before = allowance.balance().unwrap();
    let [input_slot, left_slot, right_slot, merged_slot] =
        unsafe { cell_slots(&mut *(&raw mut ACCESS_STORES), &mut *(&raw mut CELLS)) };
    let halves = [left_slot, right_slot];
    let (private, allocation, old) = unsafe {
        native_private(
            owner, allowance, physical, mapped, input_slot, address, load, store, supply,
        )
    };
    let original = private.id();
    let mut private = Some(private);

    let slot: &'static FlatStorage = unsafe {
        (&mut *(&raw mut FLAT)).write(FlatStorage::new(&mut *(&raw mut HOLDINGS)).unwrap())
    };
    let (home, position) = flat_home::supply!(4 + 3 * 2);
    let (flat, issuer, publication, delete) = slot
        .publish_supervised(
            home.directory(),
            position,
            PageCount::new(2),
            PageSize::new(PAGE).unwrap(),
            &RETIREMENT,
            Fast,
        )
        .unwrap();
    let start = PageOffset::new(0);
    let cut = PageOffset::new(1);
    let end = PageOffset::new(2);
    let windows =
        [(start, end), (start, cut), (cut, end)].map(|(a, b)| PageRange::new(a, b).unwrap());
    let hold = grant(
        &flat,
        &issuer,
        flat_supply,
        windows[0],
        FlatRight::Hold,
        &HOLD,
    );
    let holding_request = HOLD_REQUEST
        .prepare(
            HoldingOperation::HoldPrivate {
                target: flat.id(),
                at: start,
                hold: hold.reference(),
                cell: original,
            },
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_private(start, &mut private, original, hold, holding_request, Fast)
        .unwrap();
    assert!(private.is_none());
    let receipt = holding_request.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Held(held));
    holding_request.acknowledge(receipt).unwrap();
    hold.release().unwrap();
    flat_authority::root(flat_supply, &publication, hold.pend_id())
        .reclaim(Fast)
        .unwrap();
    let controls: [[fixture::Control; 2]; 3] = core::array::from_fn(|index| {
        [&CONTROLS[index][0], &CONTROLS[index][1]].map(|slot| {
            grant(
                &flat,
                &issuer,
                flat_supply,
                windows[index],
                FlatRight::Maintain,
                slot,
            )
        })
    });
    let select = grant(
        &flat,
        &issuer,
        flat_supply,
        windows[0],
        FlatRight::Select,
        &SELECT,
    );
    let split = grant(
        &flat,
        &issuer,
        flat_supply,
        windows[0],
        FlatRight::Split,
        &SPLIT,
    );
    let merge = grant(
        &flat,
        &issuer,
        flat_supply,
        windows[0],
        FlatRight::Merge,
        &MERGE,
    );
    let source = begin_maintenance(&flat, held, controls[0], &MAINTENANCE[0]);
    assert_eq!(
        flat.split(source, cut, halves, split, &FIRST_SPLIT, Fast),
        Err(flat::Error::Cell(limen_server::basis::cell::Error::Access))
    );
    assert_eq!(FIRST_SPLIT.observe(), Ok(None));
    assert_eq!(flat.inspect(start).unwrap().unwrap().held, held);
    unsafe { quiesce(&flat, source) };

    let split_receipt = flat
        .split(source, cut, halves, split, &FIRST_SPLIT, Fast)
        .unwrap();
    let ConversionReceipt::Split {
        original: replaced,
        outputs: [left, right],
    } = split_receipt
    else {
        panic!("split receipt");
    };
    assert_eq!(replaced, held);
    let midpoint = physical.start().advance(ByteLength::new(PAGE)).unwrap();
    let (prefix, suffix) = physical.split(midpoint).unwrap();
    assert_eq!([left.range, right.range], [windows[1], windows[2]]);
    assert_eq!([left.physical, right.physical], [prefix, suffix]);
    assert_ne!(left.cell, original);
    assert_ne!(right.cell, original);
    assert_ne!(left.held, held);
    assert_eq!(flat.inspect(start), Ok(Some(left)));
    assert_eq!(flat.inspect(cut), Ok(Some(right)));
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let request =
        UseRequest::for_admitted(owner.context(), owner.qualification().id(), Rights::READ);
    assert!(
        flat.select_shared(left.held, select, old, bytes, request, &ACCESS, Fast)
            .is_err()
    );
    assert_eq!(ACCESS.observe(), Ok(None));
    converted(source, false);
    let charged = allowance.balance().unwrap();
    assert_eq!(charged.occupied().get(), before.occupied().get() + 2 * PAGE);

    let inputs = [
        begin_maintenance(&flat, left.held, controls[1], &MAINTENANCE[1]),
        begin_maintenance(&flat, right.held, controls[2], &MAINTENANCE[2]),
    ];
    for input in inputs {
        unsafe { quiesce(&flat, input) };
    }
    let merge_receipt = flat
        .merge(inputs, merged_slot, merge, &MERGED, Fast)
        .unwrap();
    let ConversionReceipt::Merge { originals, output } = merge_receipt else {
        panic!("merge receipt");
    };
    assert_eq!(originals, [left.held, right.held]);
    assert_eq!(output.range, windows[0]);
    assert_eq!(output.physical, physical);
    assert_eq!(flat.inspect(start), Ok(Some(output)));
    assert_eq!(flat.inspect(cut), Ok(Some(output)));
    assert_eq!(allowance.balance(), Ok(charged));
    assert_eq!(
        flat.merge(inputs, merged_slot, merge, &MERGED, Fast),
        Ok(merge_receipt)
    );
    for input in inputs {
        converted(input, false);
    }
    MERGED.acknowledge(merge_receipt).unwrap();
    assert_eq!(FIRST_SPLIT.observe(), Ok(Some(split_receipt)));
    FIRST_SPLIT.acknowledge(split_receipt).unwrap();

    let combined = begin_maintenance(&flat, output.held, controls[0], &MAINTENANCE[0]);
    unsafe { quiesce(&flat, combined) };
    let final_receipt = flat
        .split(combined, cut, halves, split, &SECOND_SPLIT, Fast)
        .unwrap();
    let ConversionReceipt::Split { outputs: parts, .. } = final_receipt else {
        panic!("second split receipt");
    };
    assert_eq!(parts.map(|part| part.physical), [prefix, suffix]);
    for (new, old) in parts.into_iter().zip([left, right]) {
        assert_ne!(new.held, old.held);
        assert_ne!(new.cell, old.cell);
    }
    converted(combined, false);
    assert_eq!(allowance.balance(), Ok(charged));

    flat.begin_delete(delete, Fast).unwrap();
    let receiver = delete.receiver();
    let mut ids = [None; 2];
    for ((part, witness), id) in parts.into_iter().zip(WITNESSES).zip(&mut ids) {
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(flat::RetirementProgress::LocalReturn(part.cell))
        );
        let mut retired = None;
        unsafe { receiver.retire(part.cell, &mut retired, Fast) }.unwrap();
        let retired = retired.unwrap();
        assert_eq!(retired.physical(), part.physical);
        // The actual Cell attribution and its retained mapping use ended.
        // The guest still owns this exact RAM until the source return below.
        let actual = {
            let mut original = unsafe { mapped(part.physical) };
            let bytes = original.bytes();
            u64::from_ne_bytes(core::array::from_fn(|index| unsafe {
                bytes[8 + index].assume_init()
            }))
        };
        assert_eq!(actual, witness);
        let mut receipt = None;
        unsafe { retired.begin_return(&mut receipt) }.ok().unwrap();
        let receipt = receipt.unwrap();
        let done = receipt.finish(Fast).unwrap();
        assert_ne!(done.allocation, allocation);
        assert_eq!(done.physical, part.physical);
        *id = Some(receipt.id());
        receipt.acknowledge().unwrap();
    }
    assert_ne!(ids[0], ids[1]);
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(flat::RetirementProgress::Retired)
    );
    assert_eq!(flat.phase(), Ok(Phase::Retired));
    assert_eq!(SECOND_SPLIT.observe(), Ok(Some(final_receipt)));
    SECOND_SPLIT.acknowledge(final_receipt).unwrap();
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    for root in controls.into_iter().flatten().chain([select, split, merge]) {
        root.release().unwrap();
        flat_authority::root(flat_supply, &publication, root.pend_id())
            .reclaim(Fast)
            .unwrap();
    }
    assert_eq!(allowance.balance(), Ok(before));
    retire_flat(&home, position, &publication);
    write("PASS flat-conversion split=2 merge=1 native-drain=1 witness=2 return=2 stale=1\n");
}
