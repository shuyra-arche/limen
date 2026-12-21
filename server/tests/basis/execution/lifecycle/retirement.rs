//! Settle one original boot scratch Plot on the resident dispatcher stack.

use core::{
    cell::RefCell,
    mem::{MaybeUninit, align_of, size_of},
};

use metal::model::{Alignment, ByteLength, PhysicalRange};
use {
    limen_server::{
        basis::{
            hold::FlatPermit,
            material::CellPermit,
            pend::{
                Pend, PendPool,
                initial::{Handle, Initial as InitialPend, InitialSpend, Revoker},
            },
        },
        entry::boot::Boot,
        utils::{
            allocator::treaty::{
                AllocationConstruction, Allocator, Allowance, Candidate, Config, Error, Initial,
                LookupObservation, Pending, Plot, RamPurpose, RegionId, Request, ReturnReceipt,
                Returned, Search,
                pool::{GroupSlot, Pool, Stable},
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::boot::treaty::write,
};

use super::memory::mapped;
#[cfg(target_arch = "riscv64")]
use super::memory::{extent, retirement};

#[cfg(target_os = "uefi")]
use super::window;

const PAGE: u64 = 4096;
#[cfg(target_arch = "riscv64")]
const BASE: u64 = 0x8440_0000;
const CONFIG: Config = Config {
    granule: ByteLength::new(PAGE),
    maximum: ByteLength::new(PAGE),
    regions: 1,
    grains: 1,
    roots: 1,
    allocations: 1,
    returns: 2,
    allowances: 1,
    edits: 2,
};

#[cfg(target_os = "uefi")]
static WINDOW: window::Window<18> = window::Window::new();

#[cfg(target_os = "uefi")]
pub(crate) fn prepare_uefi() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

static PEND: InitialSpend = InitialSpend::new();
static CELL_SPEND: InitialSpend = InitialSpend::for_cells();
static REPLACEMENT: AllocationConstruction = AllocationConstruction::new();
static PAYLOADS: [AllocationConstruction; 4] = [const { AllocationConstruction::new() }; 4];
static OWNER: Scratch = Scratch(RefCell::new(State {
    allocation: None,
    allowance: None,
    spending: None,
    closing: None,
    receipt: None,
    cell_supply: None,
    flat_supply: None,
}));

pub(super) struct Scratch(RefCell<State>);

struct State {
    allocation: Option<Plot>,
    allowance: Option<Allowance>,
    spending: Option<Handle>,
    closing: Option<Revoker>,
    receipt: Option<ReturnReceipt>,
    cell_supply: Option<Funding<CellPermit>>,
    flat_supply: Option<Funding<FlatPermit>>,
}

type Records<P> = Pool<'static, Stable<Pend<P>>>;

static mut CELL_GROUP: [GroupSlot<'static, Stable<Pend<CellPermit>>>; 1] = [GroupSlot::EMPTY];
static mut CELL_RECORDS: MaybeUninit<Records<CellPermit>> = MaybeUninit::uninit();
static mut CELL_SUPPLY: MaybeUninit<PendPool<CellPermit>> = MaybeUninit::uninit();
static mut FLAT_GROUP: [GroupSlot<'static, Stable<Pend<FlatPermit>>>; 1] = [GroupSlot::EMPTY];
static mut FLAT_RECORDS: MaybeUninit<Records<FlatPermit>> = MaybeUninit::uninit();
static mut FLAT_SUPPLY: MaybeUninit<PendPool<FlatPermit>> = MaybeUninit::uninit();

/// This original allocation survives the dispatcher transition and is
/// returned after all memory-wait authorities settle.
pub(super) struct Funding<P: 'static> {
    pub pend: &'static PendPool<P>,
    records: &'static Records<P>,
    original: super::pend_material::Return,
}

impl<P> Funding<P> {
    pub(super) fn finish(self) {
        super::pend_material::refund(self.records, self.original);
    }
}

// Only this guest's Major accesses the owner. Its early borrow ends before
// the no-return stack switch. Neither the Trap handler nor any Minor accesses it.
unsafe impl Sync for Scratch {}

fn candidate(
    source: &'static Allocator,
    physical: PhysicalRange,
    observations: &mut [LookupObservation; 1],
) -> Option<Candidate> {
    candidate_for(source, physical, observations, RamPurpose::Metadata)
}

fn candidate_for(
    source: &'static Allocator,
    physical: PhysicalRange,
    observations: &mut [LookupObservation; 1],
    purpose: RamPurpose,
) -> Option<Candidate> {
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        physical,
        None,
        purpose,
    )
    .unwrap();
    let mut lookup = source.lookup(request, None, observations).unwrap();
    loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => return Some(candidate),
            Search::NoRange => return None,
        }
    }
}

fn observe_initial_occupation(source: &'static Allocator, allocation: &Plot) {
    let physical = allocation.physical();
    // This is the actual owner of this mapping and only this lexical
    // operation borrows it. The original writable mapping remains active.
    let mut mapping = unsafe { mapped(physical) };
    let bytes = mapping.bytes();
    type Observations = [LookupObservation; 1];
    assert!(bytes.len() >= size_of::<Observations>());
    let pointer = bytes.as_mut_ptr().cast::<Observations>();
    assert!(pointer.addr().is_multiple_of(align_of::<Observations>()));
    let observations = unsafe {
        pointer.write([LookupObservation::EMPTY]);
        &mut *pointer
    };
    assert!(candidate(source, physical, observations).is_none());
}

pub(super) fn prepare(boot: &Boot<'_>) -> &'static Scratch {
    #[cfg(target_arch = "riscv64")]
    let entire = extent(BASE, BASE + 18 * PAGE);
    #[cfg(target_os = "uefi")]
    let entire = WINDOW.inspect(boot);
    let split = entire.start().advance(ByteLength::new(2 * PAGE)).unwrap();
    let (scope, grants) = entire.split(split).unwrap();
    // Each supplier has independent, disjoint backing. The UEFI window
    // was checked for the complete private conventional range.
    let split = grants.start().advance(ByteLength::new(2 * PAGE)).unwrap();
    let (unit, remaining) = grants.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * PAGE))
        .unwrap();
    let (edges, copy) = remaining.split(split).unwrap();
    let split = copy.start().advance(ByteLength::new(4 * PAGE)).unwrap();
    let (payload, remaining) = copy.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * PAGE))
        .unwrap();
    let (queue, remaining) = remaining.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * PAGE))
        .unwrap();
    let (cage, remaining) = remaining.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * PAGE))
        .unwrap();
    let (cell, flat) = remaining.split(split).unwrap();
    let (cell_supply, flat_supply) = unsafe {
        let edges = super::pend_material::prepare(boot, edges);
        super::unit_material::prepare(boot, unit, edges);
        super::copy_material::prepare(boot, payload, edges);
        super::queue_material::prepare(boot, queue, edges);
        super::cage_material::prepare(boot, cage, edges);
        let (records, original) =
            super::pend_material::install(boot, cell, &mut *(&raw mut CELL_GROUP));
        let records = (&mut *(&raw mut CELL_RECORDS)).write(records);
        let pend = (&mut *(&raw mut CELL_SUPPLY)).write(PendPool::new(records, edges));
        let cell = Funding {
            pend,
            records,
            original,
        };
        let (records, original) =
            super::pend_material::install(boot, flat, &mut *(&raw mut FLAT_GROUP));
        let records = (&mut *(&raw mut FLAT_RECORDS)).write(records);
        let pend = (&mut *(&raw mut FLAT_SUPPLY)).write(PendPool::new(records, edges));
        (
            cell,
            Funding {
                pend,
                records,
                original,
            },
        )
    };
    #[cfg(target_arch = "riscv64")]
    let evidence = retirement(boot, scope);
    #[cfg(target_os = "uefi")]
    let evidence = {
        use limen_server::entry::boot::{Condition, Retirement};

        let mut evidence = Retirement::new(scope);
        // This window remained private and conventional across ExitBootServices.
        // Only the current writable mapping covers the scratch owner's access.
        unsafe {
            evidence.record(Condition::NoEarlyBorrow);
            evidence.record(Condition::TranslationRetired);
            evidence.record(Condition::DevicesIsolated);
        }
        evidence
    };
    let middle = scope.start().advance(ByteLength::new(PAGE)).unwrap();
    let (backing, physical) = scope.split(middle).unwrap();
    let mut geometry = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut geometry)
        .unwrap();
    assert!(regions.entries().map(|region| region.physical).eq([scope]));
    let mut root = Some(unsafe { mapped(backing) });
    let mut owner = OWNER.0.borrow_mut();
    assert!(owner.cell_supply.replace(cell_supply).is_none());
    assert!(owner.flat_supply.replace(flat_supply).is_none());
    let State {
        allocation,
        allowance,
        spending,
        closing,
        ..
    } = &mut *owner;
    let source = unsafe {
        regions.allocator(
            &mut root,
            CONFIG,
            PAGE,
            allowance,
            &mut [Initial::new(physical, allocation)],
        )
    }
    .unwrap()
    .unwrap();
    assert!(root.is_none());
    observe_initial_occupation(source, allocation.as_ref().unwrap());
    unsafe {
        PEND.publish_initial(
            allowance.as_ref().unwrap(),
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            InitialPend { spending, closing },
            Fast,
        )
    }
    .unwrap();
    &OWNER
}

impl Scratch {
    pub(super) fn settle(
        &self,
    ) -> (
        Allowance,
        RegionId,
        PhysicalRange,
        Funding<CellPermit>,
        Funding<FlatPermit>,
    ) {
        let mut owner = self.0.borrow_mut();
        let allowance = owner.allowance.take().unwrap();
        let source = allowance.source();
        let allocation = owner.allocation.take().unwrap();
        let original = allocation.id();
        let physical = allocation.physical();
        let region = allocation.region();
        let mut observations = [LookupObservation::EMPTY; 1];
        assert!(candidate(source, physical, &mut observations).is_none());

        #[cfg(target_os = "uefi")]
        WINDOW.check_root();
        // The old lookup and its exclusive scratch borrow ended on the
        // Major stack. There are no other users or device effects. The
        // canonical mapping stays valid for the source and next generation.
        unsafe { allocation.retire().begin_return(&mut owner.receipt) }
            .ok()
            .unwrap();
        let receipt = owner.receipt.as_ref().unwrap();
        assert_eq!(
            source.pending(region, &mut 0, 2),
            Ok(Pending::Found(receipt.id()))
        );
        assert!(candidate(source, physical, &mut observations).is_none());
        let returned = Returned {
            allocation: original,
            physical,
        };
        assert_eq!(receipt.finish(Fast), Ok(returned));

        let replacement = candidate(source, physical, &mut observations).unwrap();
        assert_eq!(replacement.physical(), physical);
        let spending = owner.spending.take().unwrap();
        let replacement_id = spending.reserve(replacement, &REPLACEMENT, Fast).unwrap();
        assert_ne!(replacement_id, original);
        assert_eq!(spending.issue(&REPLACEMENT, Fast), Ok(replacement_id));
        unsafe { REPLACEMENT.take(&mut owner.allocation) }.unwrap();
        let replacement = owner.allocation.take().unwrap();
        assert_eq!(replacement.id(), replacement_id);
        assert_eq!(replacement.region(), region);
        assert_eq!(replacement.physical(), physical);
        let receipt = owner.receipt.take().unwrap();
        // With one allocation slot, the replacement reused its physical
        // range and slot. The retained history still describes the old turn.
        assert_eq!(receipt.finish(Fast), Ok(returned));
        receipt.acknowledge().unwrap();
        assert_eq!(receipt.finish(Fast), Err(Error::Stale));

        // The replacement has had no mapping or other consumer.
        unsafe { replacement.retire().begin_return(&mut owner.receipt) }
            .ok()
            .unwrap();
        let receipt = owner.receipt.take().unwrap();
        assert_eq!(
            receipt.finish(Fast),
            Ok(Returned {
                allocation: replacement_id,
                physical
            }),
        );
        receipt.acknowledge().unwrap();
        let mut cell_spending = None;
        let mut cell_closing = None;
        unsafe {
            CELL_SPEND.publish_initial(
                &allowance,
                ByteLength::new(PAGE),
                Alignment::new(PAGE).unwrap(),
                InitialPend {
                    spending: &mut cell_spending,
                    closing: &mut cell_closing,
                },
                Fast,
            )
        }
        .unwrap();
        let cell_spending = cell_spending.unwrap();
        let copy = unsafe { super::copy::initialize() };
        use super::copy::Scenario;
        for (construction, scenario) in PAYLOADS.iter().zip([
            Scenario::Capabilities,
            Scenario::Bytes,
            Scenario::Close,
            Scenario::Retained,
        ]) {
            let payload =
                candidate_for(source, physical, &mut observations, RamPurpose::Cell).unwrap();
            let payload_id = cell_spending.reserve(payload, construction, Fast).unwrap();
            cell_spending.issue(construction, Fast).unwrap();
            unsafe { construction.take(&mut owner.allocation) }.unwrap();
            let payload = owner.allocation.take().unwrap();
            assert_eq!(payload.id(), payload_id);
            let returned = unsafe { super::copy::check(copy, payload, cell_spending, scenario) };
            assert_eq!(
                returned,
                Returned {
                    allocation: payload_id,
                    physical
                }
            );
            assert!(candidate(source, physical, &mut observations).is_some());
        }
        cell_closing.unwrap().revoke().unwrap();
        cell_spending.release().unwrap();
        owner.closing.take().unwrap().revoke().unwrap();
        spending.release().unwrap();
        write(
            "PASS boot-scratch runtime-stack=1 retired=1 returned=1 same-range=1 new-generation=1\n",
        );
        (
            allowance,
            region,
            physical,
            owner.cell_supply.take().unwrap(),
            owner.flat_supply.take().unwrap(),
        )
    }
}
