//! Physical conversion of a natively used ordinary Flat Holding.
use limen_server::cross::mapping::internal::Custody;

use core::mem::MaybeUninit;

use limen_server::{
    basis::{
        cell::{
            self, AccessDiscovery, AccessPreparation, AccessStorage, CellOrigin, CellSlot,
            MaintenanceMode, MaintenancePhase, Rights,
        },
        flat::ConversionSource,
        flat::{
            self, ConversionReceipt, Flat, FlatConversion, FlatIssuer, FlatPermit, FlatRetirement,
            FlatRight, FlatSlot, HeldAt, HoldingOperation, HoldingRequest, HoldingResult,
            HoldingStorage, Phase,
        },
        flat::{
            MaintenanceReceipt, MaintenanceRequest, MaintenanceRequestState, MaintenanceResult,
        },
        nest::ProjectionProgress,
        pend::{DirectSlot, HoldingAccess, initial::InitialSpend},
    },
    metal::{
        memory::{
            access::treaty::ram::MappedRange,
            allocator::treaty::{AllocationConstruction, Allowance},
        },
        platform::boot::treaty::write,
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{
    ByteLength, ByteOffset, ByteRange, InternalAddress, PageCount, PageOffset, PageRange, PageSize,
    PhysicalRange,
};

use super::{publish_data, range};

const PAGE: u64 = 4096;
const WITNESSES: [u64; 2] = [0x0123_4567_89ab_cdef, 0xfedc_ba98_7654_3210];

static SPENDING: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static CONSTRUCTION: CellOrigin = CellOrigin::new();
static ACCESS: AccessPreparation = AccessPreparation::new();
static mut ACCESS_STORES: [AccessStorage<1>; 4] = [const { AccessStorage::new() }; 4];
static mut CELLS: [MaybeUninit<CellSlot>; 4] = [const { MaybeUninit::uninit() }; 4];
static mut HOLDINGS: HoldingStorage<2> = HoldingStorage::new();
static mut FLAT: MaybeUninit<FlatSlot> = MaybeUninit::uninit();
static RETIREMENT: FlatRetirement = FlatRetirement::new();
static HOLD: DirectSlot<FlatPermit> = DirectSlot::new();
static HOLD_REQUEST: HoldingRequest = HoldingRequest::new();
static SPLIT: DirectSlot<FlatPermit> = DirectSlot::new();
static MERGE: DirectSlot<FlatPermit> = DirectSlot::new();
static CONTROLS: [[DirectSlot<FlatPermit>; 2]; 3] = [const { [const { DirectSlot::new() }; 2] }; 3];
static MAINTENANCE: [MaintenanceRequest; 3] = [const { MaintenanceRequest::new() }; 3];
static FIRST_SPLIT: FlatConversion = FlatConversion::new();
static MERGED: FlatConversion = FlatConversion::new();
static SECOND_SPLIT: FlatConversion = FlatConversion::new();

type Control = HoldingAccess<FlatPermit>;

fn grant(
    flat: &Flat,
    issuer: &FlatIssuer,
    window: PageRange,
    role: FlatRight,
    slot: &'static DirectSlot<FlatPermit>,
) -> Control {
    issuer.issue(flat, slot, window, role, Fast).unwrap().0
}

fn begin_maintenance(
    flat: &Flat,
    held: HeldAt,
    controls: [Control; 2],
    index: usize,
) -> ConversionSource {
    let [control, successor] = controls;
    let request = flat
        .prepare_maintenance(
            held,
            MaintenanceMode::ReadOnly,
            control,
            successor.reference(),
            &MAINTENANCE[index],
            Fast,
        )
        .unwrap();
    flat.accept_maintenance(held, request, successor, Fast)
        .unwrap();
    let round = flat
        .begin_maintenance(held, request, control, Fast)
        .unwrap();
    ConversionSource {
        held,
        round,
        after: None,
        request,
        control,
    }
}

unsafe fn quiesce(flat: &Flat, source: ConversionSource) {
    assert_eq!(
        unsafe { flat.advance_maintenance(source.held, source.round, Fast) },
        Ok(MaintenancePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(source.held, source.round, Fast) },
        Ok(MaintenancePhase::Quiescent { after: None })
    );
}

fn converted(source: ConversionSource) {
    let expected = MaintenanceReceipt {
        held: source.held,
        round: source.round,
        after: source.after,
        result: MaintenanceResult::Converted,
        taken_over: false,
    };
    assert_eq!(
        source.request.observe(),
        Ok(MaintenanceRequestState::Done(expected))
    );
    source.request.acknowledge(expected).unwrap();
}

unsafe fn cell_slots() -> [&'static CellSlot; 4] {
    // This fixture runs once. Each distinct resident slot and its storage
    // are claimed by this array initialization for the guest's lifetime.
    let stores: &'static mut [AccessStorage<1>; 4] = unsafe { &mut *(&raw mut ACCESS_STORES) };
    let slots: &'static mut [MaybeUninit<CellSlot>; 4] = unsafe { &mut *(&raw mut CELLS) };
    let mut pairs = stores.into_iter().zip(slots);
    core::array::from_fn(|_| {
        let (storage, slot) = pairs.next().unwrap();
        &*slot.write(CellSlot::for_ordinary(storage).unwrap())
    })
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
) {
    write("BEGIN flat conversion\n");
    let before = allowance.balance().unwrap();
    let [input_slot, left_slot, right_slot, merged_slot] = unsafe { cell_slots() };
    let halves = [left_slot, right_slot];
    let (original, allocation) = unsafe {
        publish_data(
            allowance,
            physical,
            mapped,
            input_slot,
            &SPENDING,
            &ALLOCATION,
            &CONSTRUCTION,
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    let access = CONSTRUCTION
        .prepare(
            original,
            bytes,
            cell::AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ_WRITE,
            ),
            &ACCESS,
            Fast,
        )
        .unwrap();
    let span = owner
        .reserve_span(range(address, address + 2 * PAGE).into())
        .unwrap();
    let mapping =
        unsafe { owner.map(span, InternalAddress::new(address), &ACCESS, access, Fast) }.unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ProjectionProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ProjectionProgress::Active)
    );
    for (index, witness) in WITNESSES.into_iter().enumerate() {
        let address = address + index as u64 * PAGE + 8;
        store(address, witness);
        assert_eq!(load(address), witness);
    }

    let slot: &'static FlatSlot =
        unsafe { (&mut *(&raw mut FLAT)).write(FlatSlot::new(&mut *(&raw mut HOLDINGS)).unwrap()) };
    let (flat, issuer, delete) = slot
        .publish(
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
    let hold = grant(&flat, &issuer, windows[0], FlatRight::Hold, &HOLD);
    let holding_request = HOLD_REQUEST
        .prepare(
            HoldingOperation::Hold {
                target: flat.id(),
                at: start,
                hold: hold.reference(),
                construction: &CONSTRUCTION,
                cell: original,
            },
            Fast,
        )
        .unwrap();
    let held = flat
        .hold(start, &CONSTRUCTION, original, hold, holding_request, Fast)
        .unwrap();
    let receipt = holding_request.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Held(held));
    holding_request.acknowledge(receipt).unwrap();
    hold.release().unwrap();
    let controls: [[Control; 2]; 3] = core::array::from_fn(|index| {
        [&CONTROLS[index][0], &CONTROLS[index][1]]
            .map(|slot| grant(&flat, &issuer, windows[index], FlatRight::Maintain, slot))
    });
    let split = grant(&flat, &issuer, windows[0], FlatRight::Split, &SPLIT);
    let merge = grant(&flat, &issuer, windows[0], FlatRight::Merge, &MERGE);
    let source = begin_maintenance(&flat, held, controls[0], 0);
    assert_eq!(
        flat.split(source, cut, halves, split, &FIRST_SPLIT, Fast),
        Err(flat::Error::Cell(cell::Error::Access))
    );
    assert_eq!(FIRST_SPLIT.observe(), Ok(None));
    assert_eq!(flat.inspect(start).unwrap().unwrap().held, held);
    let mut cursor = flat.maintenance_accesses(held, source.round, Fast).unwrap();
    assert_eq!(
        cursor.advance(Fast),
        Ok(AccessDiscovery::Accepted {
            consumer: mapping.consumer(),
            access
        })
    );
    owner
        .nest()
        .accept_closed_access(owner.id(), &mut cursor, mapping.consumer(), access, Fast)
        .unwrap();
    assert_eq!(cursor.advance(Fast), Ok(AccessDiscovery::End));
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ProjectionProgress::Pending)
    );
    assert_eq!(
        unsafe { owner.advance_projection(mapping, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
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
    assert_eq!(
        CONSTRUCTION.prepare(left.cell, bytes, Rights::READ, &ACCESS, Fast),
        Err(cell::Error::Scope)
    );
    CONSTRUCTION.forget_retired(original, Fast).unwrap();
    converted(source);
    let charged = allowance.balance().unwrap();
    assert_eq!(charged.occupied().get(), before.occupied().get() + 2 * PAGE);

    let inputs = [
        begin_maintenance(&flat, left.held, controls[1], 1),
        begin_maintenance(&flat, right.held, controls[2], 2),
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
        converted(input);
    }
    MERGED.acknowledge(merge_receipt).unwrap();
    assert_eq!(FIRST_SPLIT.observe(), Ok(Some(split_receipt)));
    FIRST_SPLIT.acknowledge(split_receipt).unwrap();

    let combined = begin_maintenance(&flat, output.held, controls[0], 0);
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
    converted(combined);
    assert_eq!(allowance.balance(), Ok(charged));

    flat.begin_delete(delete, Fast).unwrap();
    let receiver = delete.receiver();
    let mut ids = [None; 2];
    for ((part, witness), id) in parts.into_iter().zip(WITNESSES).zip(&mut ids) {
        assert_eq!(flat.advance_retirement(delete, Fast), Ok(Some(part.cell)));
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
    assert_eq!(flat.advance_retirement(delete, Fast), Ok(None));
    assert_eq!(flat.phase(), Ok(Phase::Retired));
    assert_eq!(SECOND_SPLIT.observe(), Ok(Some(final_receipt)));
    SECOND_SPLIT.acknowledge(final_receipt).unwrap();
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    for root in controls.into_iter().flatten().chain([split, merge]) {
        root.release().unwrap();
    }
    assert_eq!(allowance.balance(), Ok(before));
    write("PASS flat-conversion split=2 merge=1 native-drain=1 witness=2 return=2 stale=1\n");
}
