//! Exercise both maximum-fanout transactions on one target-owned allocation.
#[path = "native_destination.rs"]
mod flat_home;
use core::{fmt::Write, mem::MaybeUninit};
use {
    limen_server::{
        basis::{
            care::{CareCopy, CareReceiver, CareRequest, CareZero},
            hold::{
                self, ContentStorage, ConversionReceipt, ConversionSource, FlatConversion,
                FlatPermit, FlatRetirement, FlatRight, FlatStorage, Phase, SlotOperation,
                SlotRequest, SlotResult, SlotStorage,
            },
            material::{CellStorage, grip},
            pend::{HoldingSlot, initial::InitialSpend},
        },
        entry::boot::Boot,
        utils::{
            allocator::treaty::{AllocationConstruction, Allowance, Config},
            sync::treaty::{TurnMode::Fast, TurnWorkspace},
        },
    },
    metal::boot::treaty::console,
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{ByteLength, PageCount, PageSize, PhysicalRange},
};

#[path = "../ordinary_ram/allocation.rs"]
mod allocation;
#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../../../benches/metal/machine/stack.rs"]
mod stack;
#[path = "../pend/supply.rs"]
mod supply;
#[cfg(target_os = "uefi")]
#[path = "../../entry/boot/material/window.rs"]
mod window;

const PAGE: u64 = 4096;
const PARTS: usize = 32;
const PAGES: usize = 512;
const SLOTS: usize = PARTS + 2;
static mut ALLOWANCE: Option<Allowance> = None;
static SPENDING: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static mut ACCESS_STORES: [grip::Pool<1>; SLOTS] = [const { grip::Pool::new() }; SLOTS];
static mut CELLS: [MaybeUninit<CellStorage>; SLOTS] = [const { MaybeUninit::uninit() }; SLOTS];
static mut HOLDINGS: SlotStorage<PARTS> = SlotStorage::new();
static mut FLAT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
static RETIREMENT: FlatRetirement = FlatRetirement::new();
static GRANTS: [HoldingSlot<FlatPermit>; 5] = [const { HoldingSlot::new() }; 5];
static mut SUPPLY: supply::Storage<FlatPermit> = supply::Storage::new();
static HOLD_REQUEST: SlotRequest = SlotRequest::new();
static MAINTENANCE: [CareRequest; PARTS + 1] = [const { CareRequest::new() }; PARTS + 1];
static SPLIT: FlatConversion<PARTS> = FlatConversion::new();
static MERGE: FlatConversion<PARTS> = FlatConversion::new();
#[cfg(target_os = "uefi")]
static WINDOW: window::Window<PAGES> = window::Window::new();
#[cfg(target_os = "uefi")]
pub(crate) fn prepare() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

fn material(boot: &Boot<'_>) -> (&'static Allowance, PhysicalRange, PhysicalRange) {
    #[cfg(target_os = "uefi")]
    let (scope, evidence) = {
        use limen_server::entry::boot::{Condition, Retirement};
        let scope = WINDOW.inspect(boot);
        let mut evidence = Retirement::new(scope);
        // The conventional range belongs exclusively to this single-processor
        // fixture after handoff. No driver or earlier translation user retains it.
        unsafe {
            evidence.record(Condition::NoEarlyBorrow);
            evidence.record(Condition::TranslationRetired);
            evidence.record(Condition::DevicesIsolated);
        }
        (scope, evidence)
    };
    #[cfg(target_arch = "riscv64")]
    let (scope, evidence) = {
        let scope = memory::extent(0x8400_0000, 0x8400_0000 + PAGES as u64 * PAGE);
        (scope, memory::retirement(boot, scope))
    };
    let config = Config {
        granule: ByteLength::new(PAGE),
        maximum: ByteLength::new(PAGES as u64 * PAGE),
        regions: 1,
        grains: PAGES,
        roots: 32,
        allocations: 68,
        returns: 68,
        allowances: 1,
        edits: 2048,
    };
    let mut descriptions = [None; 1];
    let mut regions = boot
        .regions(config.granule, Some(&evidence), &mut descriptions)
        .unwrap();
    assert!(regions.entries().map(|region| region.physical).eq([scope]));
    let root_bytes = config
        .layout()
        .unwrap()
        .size()
        .next_multiple_of(PAGE as usize) as u64;
    let root = memory::extent(scope.start().get(), scope.start().get() + root_bytes);
    let length = PARTS as u64 * PAGE;
    let start = root.end().get().next_multiple_of(length);
    let data = memory::extent(start, start + length);
    let grants = memory::extent(scope.end().get() - 2 * PAGE, scope.end().get());
    assert!(scope.covers(data) && !data.overlaps(grants) && !root.overlaps(grants));
    // These disjoint ranges are claimed once by the original guest.
    let mut mapping = Some(unsafe { memory::mapped(root) });
    let receiver = unsafe { &mut *(&raw mut ALLOWANCE) };
    unsafe { regions.allocator(&mut mapping, config, length + 2 * PAGE, receiver, &mut []) }
        .unwrap()
        .unwrap();
    (receiver.as_ref().unwrap(), data, grants)
}

#[path = "conversion_fixture.rs"]
mod fixture;
use fixture::Control;
use fixture::{begin_maintenance, cell_slots, converted, quiesce};
use limen_server::basis::{
    hold::{Flat, FlatIssuer},
    pend::{PendId, PendPool, RecordCursor, RecordDiscovery, RootSupply},
};

pub(super) fn pooled_grant(
    flat: &Flat,
    issuer: &FlatIssuer,
    supply: &'static PendPool<FlatPermit>,
    window: PageRange,
    role: FlatRight,
    receiver: &'static HoldingSlot<FlatPermit>,
) -> Control {
    issuer
        .issue(flat, RootSupply::new(supply, receiver), window, role, Fast)
        .unwrap()
        .0
}

pub(super) fn reclaim(
    object: &limen_server::basis::cage::Published<limen_server::basis::hold::FlatObject<()>>,
    supply: &'static PendPool<FlatPermit>,
    original: PendId,
) {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(supply, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => {
                record.reclaim(Fast).unwrap();
                return;
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Flat authorization must remain discoverable");
}

pub(crate) fn check(boot: &Boot<'_>) {
    let (allowance, physical, grants) = material(boot);
    let before = allowance.balance().unwrap();
    let funding = unsafe { (&mut *(&raw mut SUPPLY)).fund(allowance, grants, memory::mapped) };
    let slots = unsafe { cell_slots(&mut *(&raw mut ACCESS_STORES), &mut *(&raw mut CELLS)) };
    let (material, spending, closing) = unsafe {
        allocation::allocate(allowance, physical, memory::mapped, &SPENDING, &ALLOCATION)
    };
    let private = slots[0]
        .create_private(spending, material, Fast)
        .ok()
        .unwrap();
    let original = private.id();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let mut private = Some(private);
    let slot = unsafe {
        (&mut *(&raw mut FLAT)).write(FlatStorage::new(&mut *(&raw mut HOLDINGS)).unwrap())
    };
    let (home, position) = flat_home::supply!(5);
    let (flat, issuer, object, delete) = slot
        .publish_supervised(
            home.directory(),
            position,
            PageCount::new(PARTS as u64),
            PageSize::new(PAGE).unwrap(),
            &RETIREMENT,
            Fast,
        )
        .unwrap();
    let start = PageOffset::new(0);
    let extent = PageRange::new(start, PageOffset::new(PARTS as u64)).unwrap();
    let [hold, split, merge, current, successor] = core::array::from_fn(|i| {
        pooled_grant(
            &flat,
            &issuer,
            funding.pend,
            extent,
            [
                FlatRight::Hold,
                FlatRight::Split,
                FlatRight::Merge,
                FlatRight::Maintain,
                FlatRight::Maintain,
            ][i],
            &GRANTS[i],
        )
    });
    let hold_request = HOLD_REQUEST
        .prepare(
            SlotOperation::hold_private(flat.id(), start, hold.reference(), original),
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_private(start, &mut private, original, hold, hold_request, Fast)
        .unwrap();
    assert!(private.is_none());
    let receipt = hold_request.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, SlotResult::Held(held));
    hold_request.acknowledge(receipt).unwrap();
    let mut source = begin_maintenance(&flat, held, [current, successor], &MAINTENANCE[0]);
    unsafe { quiesce(&flat, source) };
    source
        .request
        .takeover(&flat, held, source.round, successor, Fast)
        .unwrap();
    let active = source.request.observe().unwrap();
    let admission = source
        .round
        .observe_quiescence(&flat, held, None, Fast)
        .unwrap();
    assert_eq!(
        source
            .request
            .open(&flat, held, source.round, None, current, Fast),
        Err(hold::Error::Scope)
    );
    assert_eq!(source.request.observe(), Ok(active));
    assert!(source.round.observe_quiescence(&flat, held, None, Fast) == Ok(admission));
    source.control = successor;
    let cuts: [_; PARTS - 1] = core::array::from_fn(|i| PageOffset::new(i as u64 + 1));
    let outputs = core::array::from_fn(|i| slots[i + 1]);
    let charged = allowance.balance().unwrap();
    let mark = unsafe { stack::Watermark::paint(boot.stack_range()) };
    let split_receipt = flat
        .split_many(source, &cuts, outputs, split, &SPLIT, Fast)
        .unwrap();
    mark.report("flat-split-32");
    let ConversionReceipt::Split {
        original: replaced,
        outputs: parts,
    } = split_receipt
    else {
        panic!("split receipt")
    };
    assert_eq!(replaced, held);
    converted(source, true);
    let inputs = core::array::from_fn(|i| {
        let part = parts[i];
        let address = physical.start().get() + i as u64 * PAGE;
        let offset = PageOffset::new(i as u64);
        assert_eq!(
            part.range,
            PageRange::new(offset, PageOffset::new(i as u64 + 1)).unwrap()
        );
        assert_eq!(part.physical, memory::extent(address, address + PAGE));
        assert_ne!(part.held, held);
        assert_ne!(part.cell, original);
        assert_eq!(flat.inspect(offset), Ok(Some(part)));
        let input = begin_maintenance(&flat, part.held, [current, successor], &MAINTENANCE[i + 1]);
        unsafe { quiesce(&flat, input) };
        input
    });
    let mark = unsafe { stack::Watermark::paint(boot.stack_range()) };
    let merged = flat
        .merge_many(inputs, slots[SLOTS - 1], merge, &MERGE, Fast)
        .unwrap();
    mark.report("flat-merge-32");
    let ConversionReceipt::Merge { originals, output } = merged else {
        panic!("merge receipt")
    };
    assert_eq!(originals, parts.map(|part| part.held));
    assert_eq!(output.physical, physical);
    assert_eq!(output.range, extent);
    for (input, part) in inputs.into_iter().zip(parts) {
        assert_ne!(output.cell, part.cell);
        assert_ne!(output.held, part.held);
        assert_eq!(flat.inspect(part.range.start()), Ok(Some(output)));
        converted(input, false);
    }
    assert_eq!(allowance.balance(), Ok(charged));
    // All thirty-two transient outputs and every source are gone. Both
    // directions must still reproduce the exact scoped public positions.
    assert_eq!(
        flat.split_many(source, &cuts, outputs, split, &SPLIT, Fast),
        Ok(split_receipt)
    );
    assert_eq!(
        flat.merge_many(inputs, slots[SLOTS - 1], merge, &MERGE, Fast),
        Ok(merged)
    );
    assert_eq!(allowance.balance(), Ok(charged));
    SPLIT.acknowledge(split_receipt).unwrap();
    MERGE.acknowledge(merged).unwrap();
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::LocalReturn(output.cell))
    );
    let mut returned = None;
    unsafe { delete.receiver().retire(output.cell, &mut returned, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { returned.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(hold::RetirementProgress::Retired)
    );
    assert_eq!(flat.phase(), Ok(Phase::Retired));
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    for authority in [hold, split, merge, current, successor] {
        authority.release().unwrap();
        reclaim(&object, funding.pend, authority.pend_id());
    }
    unsafe { funding.finish() };
    assert_eq!(allowance.balance(), Ok(before));
    let mut out = console().unwrap();
    macro_rules! layout {
        ($($kind:ty),+ $(,)?) => {
            $(writeln!(out, "layout,{},bytes={}", stringify!($kind), size_of::<$kind>()).unwrap();)+
        };
    }
    layout!(
        CellStorage,
        grip::Pool<1>,
        grip::Pool<8>,
        FlatStorage,
        SlotStorage<1>,
        SlotStorage<32>,
        ContentStorage<1>,
        ContentStorage<32>,
        CareReceiver,
        hold::ContentEvidenceReceiver,
        hold::RecoveryReceiver,
        hold::RecoveryDeleteReceiver,
        CareRequest,
        CareZero,
        CareCopy,
        FlatConversion<32>,
        ConversionReceipt<32>,
        [ConversionSource; 32],
        TurnWorkspace<50>,
        TurnWorkspace<267>
    );
    writeln!(
        out,
        "PASS flat-conversion split=32 merge=32 source-refunded=1"
    )
    .unwrap();
}
