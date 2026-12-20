use core::mem::MaybeUninit;
use std::{boxed::Box, cell::RefCell, vec::Vec};
use {
    crate::entry::boot::{
        Boot, Regions, Retirement,
        tests::{describe, image, organization::retired, range},
    },
    metal::{boot::handoff::Descriptions, firmware::treaty::map::FirmwareMap},
};
use {
    crate::{
        basis::pend::{
            Error as PendError,
            initial::{Handle, Initial as InitialPend, InitialSpend, Revoker},
        },
        utils::{
            allocator::treaty::{
                Allocator, Allowance, BudgetObservation, BudgetProgress, Config, ConversionInput,
                Error, Initial, LookupObservation, MAX_CONVERSION_PARTS, Pending, Plot,
                RamPurpose::Metadata, RegionDescription, RegionOrigin, Request, Retired,
                ReturnReceipt, Search,
            },
            sync::treaty::{
                TurnAcquireError, TurnLock,
                TurnMode::{Fast, Slow},
                TurnWorkspace,
            },
        },
    },
    metal::memory::access::treaty::ram::MappedRange,
};
use {
    limen_treaty::model::PageRange,
    metal::model::{Alignment, ByteLength, PhysicalRange},
};

use crate::basis::{
    care::{CareRequest, CareRequestId},
    cell::CellId,
    hold::{
        self, Flat, FlatIssuer, FlatPermit, FlatRetirement, FlatRight, FlatStorage, HeldAt,
        SlotOperation, SlotRequest, SlotResult, SlotStorage,
    },
    material::{CareId, CareMode},
    pend::{
        BranchRevoker, DeliveryMode, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, HoldingSlot,
        MAX_DEPTH, RootSupply,
    },
};

const PAGE: u64 = 4096;
const BASE: u64 = 0x100_000;
const ATTRIBUTES: RegionOrigin = RegionOrigin::Uefi { attributes: 8 };
const CONFIG: Config = Config {
    granule: ByteLength::new(PAGE),
    maximum: ByteLength::new(16 * PAGE),
    regions: 3,
    grains: 16,
    roots: 8,
    allocations: 4,
    returns: 6,
    allowances: 2,
    edits: 128,
};

#[path = "flat_conversion.rs"]
mod flat_conversion;

#[path = "../../basis/hold/instance_reuse.rs"]
mod flat_instance_reuse;
#[path = "../../basis/hold/recoverable_integration.rs"]
mod recoverable_integration;
#[path = "../../basis/hold/shared.rs"]
mod shared;

fn pages(first: u64, last: u64) -> PhysicalRange {
    range(BASE + first * PAGE, BASE + last * PAGE)
}

fn flat_slot<const N: usize>() -> &'static FlatStorage {
    let storage = Box::leak(Box::new(SlotStorage::<N>::new()));
    Box::leak(Box::new(FlatStorage::new(storage).unwrap()))
}

fn flat_retirement() -> &'static FlatRetirement {
    Box::leak(Box::new(FlatRetirement::new()))
}

fn slot_request() -> &'static SlotRequest {
    Box::leak(Box::new(SlotRequest::new()))
}

// Use the actual published object's disposition rather than a parallel Cell source.
fn place_shared_cell(
    flat: &Flat,
    at: limen_treaty::model::PageOffset,
    object: &crate::basis::cage::Published<crate::basis::material::CellObject>,
    cell: CellId,
    hold: HoldingAccess<FlatPermit>,
) -> Result<HeldAt, hold::Error> {
    let ticket = slot_request().prepare(
        SlotOperation::hold_shared(
            flat.id(),
            at,
            hold.reference(),
            object.publication_id(),
            cell,
        ),
        Fast,
    )?;
    let result = flat.hold_shared(at, object, cell, hold, ticket, Fast);
    if let Ok(held) = result {
        let receipt = ticket.receipt()?.expect("committed Holding");
        assert_eq!(receipt.result, SlotResult::Held(held));
        ticket.acknowledge(receipt)?;
    } else {
        assert_eq!(ticket.receipt(), Ok(None));
        ticket.cancel()?;
    }
    result
}

// The fixture owns each actual independent grant tree and its original
// allocation receipts. Holding moves update only the recorded receiver.
struct GrantTree {
    funding: super::pool::FundedPendPool<FlatPermit>,
    records: Vec<(
        crate::basis::pend::PooledRecord<FlatPermit>,
        Option<HoldingAccess<FlatPermit>>,
    )>,
}

struct FundedFlat {
    home: crate::basis::cage::CageOwner,
    position: &'static crate::basis::cage::ObjectSlot<hold::FlatObject<()>>,
    object: crate::basis::cage::Published<hold::FlatObject<()>>,
    trees: RefCell<Vec<GrantTree>>,
}

impl FundedFlat {
    fn publish<const ROOTS: usize>(
        slot: &'static FlatStorage,
        pages: metal::model::PageCount,
        granule: metal::model::PageSize,
    ) -> (Flat, FlatIssuer, hold::FlatDelete, Self) {
        let (flat, issuer, delete, home, position, object) = slot
            .publish_test_owner::<ROOTS>(pages, granule, flat_retirement(), Fast)
            .unwrap();
        (
            flat,
            issuer,
            delete,
            Self {
                home,
                position,
                object,
                trees: RefCell::new(Vec::new()),
            },
        )
    }

    fn grant(
        &self,
        flat: &Flat,
        issuer: &FlatIssuer,
        range: PageRange,
        right: FlatRight,
    ) -> (HoldingAccess<FlatPermit>, BranchRevoker) {
        let funding = super::fund_pend_pool();
        let receiver = Box::leak(Box::new(HoldingSlot::new()));
        let (grant, revoke) = issuer
            .issue(
                flat,
                RootSupply::new(funding.supply, receiver),
                range,
                right,
                Fast,
            )
            .unwrap();
        let record = funding.root(&self.object, grant.pend_id());
        self.trees.borrow_mut().push(GrantTree {
            funding,
            records: std::vec![(record, Some(grant))],
        });
        (grant, revoke)
    }

    fn derive(
        &self,
        flat: &Flat,
        issuer: &FlatIssuer,
        parent: HoldingAccess<FlatPermit>,
    ) -> (HoldingAccess<FlatPermit>, BranchRevoker) {
        let mut trees = self.trees.borrow_mut();
        let tree = trees
            .iter_mut()
            .find(|tree| tree.records.iter().any(|(_, held)| *held == Some(parent)))
            .expect("original grant tree");
        let receiver = Box::leak(Box::new(HoldingSlot::new()));
        let (child, revoke) = issuer
            .derive_test_grant(flat, parent, tree.funding.supply, receiver, Fast)
            .unwrap();
        let record = tree.funding.child(child.pend_id());
        tree.records.push((record, Some(child)));
        (child, revoke)
    }

    fn replace_holding(
        &self,
        original: HoldingAccess<FlatPermit>,
        next: Option<HoldingAccess<FlatPermit>>,
    ) {
        let mut trees = self.trees.borrow_mut();
        let entry = trees
            .iter_mut()
            .flat_map(|tree| tree.records.iter_mut())
            .find(|(_, held)| *held == Some(original))
            .expect("original installed holding");
        entry.1 = next;
    }

    fn move_grant(&self, grant: HoldingAccess<FlatPermit>) -> HoldingAccess<FlatPermit> {
        let receiver = Box::leak(Box::new(HoldingSlot::<FlatPermit>::new()));
        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        grant.plan(&mut plan).unwrap();
        receiver.plan(&mut plan);
        let moved = plan
            .acquire(Fast, |held| {
                grant.deliver(held, receiver, DeliveryMode::Transfer)
            })
            .unwrap()
            .unwrap();
        self.replace_holding(grant, Some(moved));
        moved
    }

    fn release(&self, grant: HoldingAccess<FlatPermit>) {
        grant.release().unwrap();
        self.replace_holding(grant, None);
    }

    fn finish(self) {
        use crate::basis::cage::{CloseProgress, ObjectProgress};
        for tree in self.trees.into_inner() {
            for (record, held) in tree.records.into_iter().rev() {
                if let Some(held) = held {
                    held.release().unwrap();
                }
                record.reclaim(Fast).unwrap();
            }
            tree.funding.finish();
        }
        self.object.revoke(Fast).unwrap();
        assert_eq!(self.object.advance(Fast).unwrap(), ObjectProgress::Detached);
        let returned = self.position.returned().unwrap().unwrap();
        let _ = returned.take().unwrap();
        returned.retire(Fast).unwrap();
        self.home.begin_close().unwrap();
        assert!((0..16).any(|_| self.home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
}

fn begin_flat_maintenance(
    flat: &Flat,
    at: HeldAt,
    mode: CareMode,
    current: HoldingAccess<FlatPermit>,
    successor: HoldingAccess<FlatPermit>,
    request: &'static CareRequest,
) -> (CareRequestId, CareId) {
    let ticket = flat
        .prepare_maintenance(at, mode, current, successor.reference(), request, Fast)
        .unwrap();
    flat.accept_maintenance(at, ticket, successor, Fast)
        .unwrap();
    let round = flat.begin_maintenance(at, ticket, current, Fast).unwrap();
    (ticket, round)
}

#[repr(align(4096))]
struct Mapped([MaybeUninit<u8>; 2 * PAGE as usize]);

#[repr(align(8))]
struct Descriptors([u8; 40]);

pub(super) fn bootstrap(
    operation: impl FnOnce(&mut Regions<'_>, &mut Option<MappedRange<'static>>),
) {
    bootstrap_at(BASE, operation);
}

fn bootstrap_at(
    base: u64,
    operation: impl FnOnce(&mut Regions<'_>, &mut Option<MappedRange<'static>>),
) {
    let mut descriptors = Descriptors([0; 40]);
    let scope = range(base, base + 13 * PAGE);
    describe(&mut descriptors.0, 7, scope.start().get(), 13, 8);
    let map = FirmwareMap::new(&descriptors.0, 40, 1, 1).unwrap();
    let descriptions = Descriptions::new();
    let boot = Boot::new(0, image(), Some(map), &descriptions);
    let exclusions = boot.exclusions_for(image(), image());
    let evidence = retired(scope);
    let mut scratch = [None; 3];
    let mut regions = Regions::organize(
        &boot,
        &exclusions,
        ByteLength::new(PAGE),
        Some(&evidence),
        &mut scratch,
    )
    .unwrap();
    let backing = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
    let physical = range(base + 4 * PAGE, base + 6 * PAGE);
    let mut mapping = Some(unsafe { MappedRange::new(physical, &mut backing.0) }.unwrap());
    operation(&mut regions, &mut mapping);
}

fn provision(
    config: Config,
    capacity: u64,
    initial: &mut Option<Plot>,
    allowance: &mut Option<Allowance>,
) {
    bootstrap(|regions, mapping| {
        // Drop the transient source result. The receiver keeps the original
        // close handle, its exact source, and the separate material receiver.
        assert!(
            unsafe {
                regions.allocator(
                    mapping,
                    config,
                    capacity,
                    allowance,
                    &mut [Initial::new(pages(0, 3), initial)],
                )
            }
            .unwrap()
            .is_some()
        );
        assert!(mapping.is_none());
        assert_eq!(regions.entries().count(), 0);
    });
}

fn source(initial: &mut Option<Plot>, capacity: u64) -> (&'static Allocator, Allowance) {
    let mut receiver = None;
    provision(CONFIG, capacity, initial, &mut receiver);
    let allowance = receiver.unwrap();
    (allowance.source(), allowance)
}

/// Real allocator material for tests that need an ordinary Cell, without
/// importing the allocator's other test fixtures into Basis.
pub(crate) fn cell_allowance() -> Allowance {
    source(&mut None, 8 * PAGE).1
}

pub(crate) fn one_cell_page(
    allowance: &Allowance,
) -> (
    crate::utils::allocator::treaty::MappedStorage<'static>,
    Handle,
    Revoker,
) {
    use crate::utils::allocator::treaty::{AllocationConstruction, MappedStorage, RamPurpose};
    let space = Box::leak(Box::new(InitialSpend::for_cells()));
    let mut spending = None;
    let mut closing = None;
    let alignment = Alignment::new(PAGE).unwrap();
    let length = ByteLength::new(PAGE);
    unsafe {
        space.publish_initial(
            allowance,
            length,
            alignment,
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let request = Request::new(
        length,
        alignment,
        pages(6, 13),
        Some(ATTRIBUTES),
        RamPurpose::Cell,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 3];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("one actual ordinary source page"),
        }
    };
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    let id = spending.reserve(candidate, position, Fast).unwrap();
    assert_eq!(spending.issue(position, Fast), Ok(id));
    let mut allocation = None;
    unsafe { position.take(&mut allocation) }.unwrap();
    let allocation = allocation.unwrap();
    let bytes = Box::leak(Box::new(Mapped(
        [MaybeUninit::new(0x7b); 2 * PAGE as usize],
    )));
    let mapping =
        unsafe { MappedRange::new(allocation.physical(), &mut bytes.0[..PAGE as usize]) }.unwrap();
    let material = unsafe { MappedStorage::prepare(allocation, mapping) }
        .ok()
        .unwrap();
    (material, spending, closing.unwrap())
}

fn begin_return(material: Retired) -> ReturnReceipt {
    let mut receiver = None;
    // The fixture retains the original receipt through settlement.
    unsafe { material.begin_return(&mut receiver) }
        .ok()
        .unwrap();
    receiver.unwrap()
}

fn inspect_budget(source: &Allocator) -> Result<(ByteLength, ByteLength), Error> {
    let mut observations = [BudgetObservation::EMPTY; 3];
    let mut budget = source.budget(&mut observations)?;
    loop {
        match budget.step()? {
            BudgetProgress::Pending => {}
            BudgetProgress::Complete(managed, unassigned) => return Ok((managed, unassigned)),
        }
    }
}

fn initial_capacity(source: &Allocator) -> u64 {
    let root_pages = CONFIG.layout().unwrap().size().div_ceil(PAGE as usize) as u64;
    assert_eq!(source.root(), pages(4, 4 + root_pages));
    (13 - root_pages) * PAGE
}

#[test]
fn only_the_original_source_can_resolve_region_and_allowance_slots() {
    use crate::utils::sync::treaty::TurnWorkspace;

    let mut original = None;
    let (source, allowance) = source(&mut original, 4 * PAGE);
    let original = original.unwrap();
    let region = original.region();
    let candidate = source.allowance_candidate().unwrap();
    let mut other_allowance = None;
    let other_base = BASE + 32 * PAGE;
    bootstrap_at(other_base, |regions, mapping| {
        unsafe { regions.allocator(mapping, CONFIG, PAGE, &mut other_allowance, &mut []) }
            .unwrap()
            .unwrap();
    });
    let other_allowance = other_allowance.unwrap();
    let other = other_allowance.source();
    let other_region = other.regions().next().unwrap().0;
    let other_candidate = other.allowance_candidate().unwrap();
    assert_ne!(region, other_region);
    assert_ne!(allowance.id(), other_allowance.id());
    assert_ne!(candidate, other_candidate);

    let budget = inspect_budget(source)
        .map(|(total, unassigned)| (total.get(), unassigned.get()))
        .unwrap();
    let other_budget = inspect_budget(other)
        .map(|(total, unassigned)| (total.get(), unassigned.get()))
        .unwrap();
    let mut work = TurnWorkspace::<4>::new();
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        range(other_base, other_base + 13 * PAGE),
        None,
        Metadata,
    )
    .unwrap();
    assert!(matches!(
        other.lookup(request, Some(region), &mut [LookupObservation::EMPTY; 3]),
        Err(Error::Stale)
    ));
    assert_eq!(
        other.plan_allowance(
            &mut work.plan(),
            candidate,
            &[(other_region, ByteLength::new(PAGE))]
        ),
        Err(Error::Stale)
    );
    assert_eq!(
        other.plan_allowance(
            &mut work.plan(),
            other_candidate,
            &[(region, ByteLength::new(PAGE))]
        ),
        Err(Error::Stale)
    );
    assert_eq!(
        other.plan_transfer(&mut work.plan(), allowance.id(), other_allowance.id()),
        Err(Error::Stale)
    );
    assert_eq!(allowance.shut(Some(other_region), Fast), Err(Error::Stale));
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok(budget)
    );
    assert_eq!(
        inspect_budget(other).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok(other_budget)
    );

    allowance.shut(Some(region), Fast).unwrap();
    let (allowance, failure) = allowance.reclaim(Fast).err().unwrap();
    assert_eq!(failure, Error::Balance);
    let receipt = begin_return(unsafe { original.retire() });
    let mut cursor = 0;
    assert_eq!(other.pending(region, &mut cursor, 1), Err(Error::Stale));
    assert_eq!(cursor, 0);
    assert_eq!(other.finish_return(receipt.id(), Fast), Err(Error::Stale));
    assert_eq!(
        source.pending(region, &mut cursor, 1),
        Ok(Pending::Found(receipt.id()))
    );
    source.finish_return(receipt.id(), Fast).unwrap();
    allowance.reclaim(Fast).ok().unwrap();
    receipt.acknowledge().unwrap();
    assert_eq!(
        inspect_budget(other).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok(other_budget)
    );

    other_allowance.shut(Some(other_region), Fast).unwrap();
    other_allowance.reclaim(Fast).ok().unwrap();
}

fn metadata_spending(allowance: &Allowance) -> (Handle, Revoker) {
    let space = Box::leak(Box::new(InitialSpend::new()));
    let mut spending = None;
    let mut closing = None;
    unsafe {
        space.publish_initial(
            allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    (spending.unwrap(), closing.unwrap())
}

fn metadata_candidate(source: &'static Allocator) -> crate::utils::allocator::treaty::Candidate {
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(3, 4),
        Some(ATTRIBUTES),
        Metadata,
    )
    .unwrap();
    let Search::Candidate(candidate) = source
        .lookup(request, None, &mut [LookupObservation::EMPTY; 3])
        .unwrap()
        .step()
        .unwrap()
    else {
        panic!("expected the fixture's free metadata page");
    };
    candidate
}

#[test]
fn initial_pend_limits_and_revalidates_the_original_spender() {
    use crate::utils::{
        allocator::treaty::{AllocationConstruction, RamPurpose},
        sync::treaty::TurnWorkspace,
    };
    use std::{sync::mpsc::sync_channel, thread};

    let cancelled = &*Box::leak(Box::new(AllocationConstruction::new()));
    let issued = Box::leak(Box::new(AllocationConstruction::new()));
    let mut initial = None;
    let (allowance, before, issued_id) = {
        let (source, allowance) = source(&mut initial, 8 * PAGE);
        let space = Box::leak(Box::new(InitialSpend::new()));
        let other = Box::leak(Box::new(InitialSpend::new()));
        let mut spending = None;
        let mut closing = None;
        let mut different = None;
        let mut other_closing = None;
        unsafe {
            assert_eq!(
                space.publish_initial(
                    &allowance,
                    ByteLength::new(0),
                    Alignment::new(PAGE).unwrap(),
                    InitialPend {
                        spending: &mut spending,
                        closing: &mut closing,
                    },
                    Fast
                ),
                Err(PendError::Source(Error::PermitLimit))
            );
            assert!(spending.is_none() && closing.is_none());
            space
                .publish_initial(
                    &allowance,
                    ByteLength::new(PAGE),
                    Alignment::new(PAGE).unwrap(),
                    InitialPend {
                        spending: &mut spending,
                        closing: &mut closing,
                    },
                    Fast,
                )
                .unwrap();
            let mut duplicate_spending = None;
            let mut duplicate_closing = None;
            assert_eq!(
                space.publish_initial(
                    &allowance,
                    ByteLength::new(PAGE),
                    Alignment::new(PAGE).unwrap(),
                    InitialPend {
                        spending: &mut duplicate_spending,
                        closing: &mut duplicate_closing,
                    },
                    Fast,
                ),
                Err(PendError::Installed)
            );
            assert!(duplicate_spending.is_none() && duplicate_closing.is_none());
            assert_eq!(
                other.publish_initial(
                    &allowance,
                    ByteLength::new(PAGE),
                    Alignment::new(PAGE).unwrap(),
                    InitialPend {
                        spending: &mut different,
                        closing: &mut closing,
                    },
                    Fast
                ),
                Err(PendError::Receiver)
            );
            assert!(different.is_none());
            other
                .publish_initial(
                    &allowance,
                    ByteLength::new(PAGE),
                    Alignment::new(PAGE).unwrap(),
                    InitialPend {
                        spending: &mut different,
                        closing: &mut other_closing,
                    },
                    Fast,
                )
                .unwrap();
        }
        let handle = spending.unwrap();
        let revoker = closing.unwrap();
        let different = different.unwrap();
        let other_revoker = other_closing.unwrap();
        let candidate = |length, alignment, purpose| {
            let request = Request::new(
                ByteLength::new(length),
                Alignment::new(alignment).unwrap(),
                pages(6, 13),
                None,
                purpose,
            )
            .unwrap();
            let mut lookup_observations = [LookupObservation::EMPTY; 3];
            let mut lookup = source
                .lookup(request, None, &mut lookup_observations)
                .unwrap();
            loop {
                match lookup.step().unwrap() {
                    Search::Pending => {}
                    Search::Candidate(candidate) => break candidate,
                    Search::NoRange => panic!("expected a candidate in the fixture"),
                }
            }
        };
        let before = allowance.balance().unwrap();
        for invalid in [
            candidate(PAGE, PAGE, RamPurpose::Cell),
            candidate(2 * PAGE, PAGE, Metadata),
            candidate(PAGE, 2 * PAGE, Metadata),
        ] {
            assert_eq!(
                handle.reserve(invalid, cancelled, Fast),
                Err(PendError::Source(Error::PermitLimit))
            );
        }
        assert_eq!(allowance.balance(), Ok(before));

        let valid = candidate(PAGE, PAGE, Metadata);
        let (entered, held) = sync_channel(0);
        let (release, released) = sync_channel(0);
        thread::scope(|scope| {
            scope.spawn(move || {
                let mut work = TurnWorkspace::<1>::new();
                let mut plan = work.plan();
                cancelled.plan(&mut plan).unwrap();
                plan.acquire(Fast, |_| {
                    entered.send(()).unwrap();
                    released.recv().unwrap();
                })
                .unwrap();
            });
            held.recv().unwrap();
            let result = handle.reserve(valid, cancelled, Fast);
            release.send(()).unwrap();
            assert_eq!(result, Err(PendError::Acquire(TurnAcquireError::Busy)));
        });
        assert_eq!(allowance.balance(), Ok(before));
        handle.reserve(valid, cancelled, Fast).unwrap();
        assert_eq!(cancelled.cancel(Fast), Err(Error::Receiver));
        assert_eq!(
            different.issue(cancelled, Fast),
            Err(PendError::Source(Error::PermitOrigin))
        );
        assert_eq!(revoker.revoked(), Ok(false));
        revoker.revoke().unwrap();
        assert_eq!(handle.issue(cancelled, Fast), Err(PendError::Revoked));
        assert_eq!(allowance.balance().unwrap().reserved().get(), PAGE);
        assert_eq!(
            handle.reserve(valid, cancelled, Fast),
            Err(PendError::Revoked)
        );
        handle.release().unwrap();
        assert_eq!(handle.release(), Err(PendError::Exhausted));
        assert_eq!(handle.check_origin(&allowance), Err(PendError::Exhausted));
        assert_eq!(revoker.revoked(), Ok(true));
        assert_eq!(revoker.revoke(), Ok(()));
        assert_eq!(
            unsafe {
                space.publish_initial(
                    &allowance,
                    ByteLength::new(PAGE),
                    Alignment::new(PAGE).unwrap(),
                    InitialPend {
                        spending: &mut None,
                        closing: &mut None,
                    },
                    Fast,
                )
            },
            Err(PendError::Exhausted)
        );
        assert_eq!(other_revoker.revoked(), Ok(false));
        let id = different
            .reserve(candidate(PAGE, PAGE, Metadata), issued, Fast)
            .unwrap();
        assert_eq!(different.issue(issued, Fast), Ok(id));
        different.release().unwrap();
        assert_eq!(
            different.check_origin(&allowance),
            Err(PendError::Exhausted)
        );
        assert_eq!(other_revoker.revoked(), Ok(false));
        other_revoker.revoke().unwrap();
        assert_eq!(other_revoker.revoked(), Ok(true));
        assert_eq!(
            different.check_origin(&allowance),
            Err(PendError::Exhausted)
        );
        (allowance, before, id)
    };

    // The recovery owner starts with the original receivers. The boot source
    // binding and both spending holdings are gone.
    cancelled.shut().unwrap();
    assert_eq!(cancelled.cancel(Fast), Ok(()));
    assert_eq!(cancelled.cancel(Fast), Ok(()));
    assert_eq!(allowance.balance().unwrap().reserved().get(), 0);
    let mut material = None;
    unsafe { issued.take(&mut material) }.unwrap();
    let mut receipt = None;
    let material = material.unwrap();
    assert_eq!(material.initial_access(), None);
    let retired = unsafe { material.retire() };
    unsafe { retired.begin_return(&mut receipt) }.ok().unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.acknowledge(), Err(Error::Stale));
    assert_eq!(receipt.finish(Fast).unwrap().allocation, issued_id);
    assert_eq!(receipt.finish(Fast).unwrap().allocation, issued_id);
    receipt.acknowledge().unwrap();
    assert_eq!(receipt.finish(Fast), Err(Error::Stale));
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn table_page_spending_retains_its_origin_and_bounds() {
    use crate::utils::allocator::treaty::{
        AllocationConstruction, InitialAccess, RamPurpose::PageTable,
    };

    let mut initial = None;
    let (source, allowance) = source(&mut initial, 8 * PAGE);
    assert_eq!(initial.as_ref().unwrap().initial_access(), None);
    let (metadata, _) = metadata_spending(&allowance);
    let table_spending = || {
        let space = Box::leak(Box::new(InitialSpend::for_page_tables()));
        let mut spending = None;
        let mut closing = None;
        unsafe {
            space.publish_initial(
                &allowance,
                ByteLength::new(2 * PAGE),
                Alignment::new(2 * PAGE).unwrap(),
                InitialPend {
                    spending: &mut spending,
                    closing: &mut closing,
                },
                Fast,
            )
        }
        .unwrap();
        (spending.unwrap(), closing.unwrap())
    };
    let (spending, revoker) = table_spending();
    let (other, other_revoker) = table_spending();
    let candidate = |length, alignment| {
        let request = Request::new(
            ByteLength::new(length),
            Alignment::new(alignment).unwrap(),
            pages(6, 13),
            Some(ATTRIBUTES),
            PageTable,
        )
        .unwrap();
        let mut observations = [LookupObservation::EMPTY; 3];
        let mut lookup = source.lookup(request, None, &mut observations).unwrap();
        loop {
            match lookup.step().unwrap() {
                Search::Pending => {}
                Search::Candidate(candidate) => break candidate,
                Search::NoRange => panic!("expected room for table-page spending"),
            }
        }
    };

    let before = allowance.balance().unwrap();
    let receiver = Box::leak(Box::new(AllocationConstruction::new()));
    let valid = candidate(2 * PAGE, 2 * PAGE);
    assert_eq!(valid.physical().start().get() % (2 * PAGE), 0);
    assert_eq!(
        metadata.reserve(candidate(PAGE, PAGE), receiver, Fast),
        Err(PendError::Source(Error::PermitLimit))
    );
    for invalid in [
        metadata_candidate(source),
        candidate(3 * PAGE, PAGE),
        candidate(PAGE, 4 * PAGE),
    ] {
        assert_eq!(
            spending.reserve(invalid, receiver, Fast),
            Err(PendError::Source(Error::PermitLimit))
        );
    }
    assert_eq!(allowance.balance(), Ok(before));

    let id = spending.reserve(valid, receiver, Fast).unwrap();
    assert_eq!(
        other.issue(receiver, Fast),
        Err(PendError::Source(Error::PermitOrigin))
    );
    assert_eq!(allowance.balance().unwrap().reserved().get(), 2 * PAGE);
    assert_eq!(spending.issue(receiver, Fast), Ok(id));
    revoker.revoke().unwrap();
    spending.release().unwrap();
    let mut material = None;
    unsafe { receiver.take(&mut material) }.unwrap();
    let material = material.unwrap();
    assert_eq!(material.id(), id);
    assert_eq!(material.physical(), valid.physical());
    assert_eq!(material.initial_access(), Some(InitialAccess::ReadWrite));

    let receipt = begin_return(unsafe { material.retire() });
    assert_eq!(receipt.finish(Fast).unwrap().allocation, id);
    assert_eq!(receipt.finish(Fast).unwrap().physical, valid.physical());
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(before));

    let receiver = Box::leak(Box::new(AllocationConstruction::new()));
    let id = other
        .reserve(candidate(2 * PAGE, 2 * PAGE), receiver, Fast)
        .unwrap();
    assert_eq!(other.issue(receiver, Fast), Ok(id));
    let mut material = None;
    unsafe { receiver.take(&mut material) }.unwrap();
    let material = material.unwrap();
    assert_eq!(material.initial_access(), Some(InitialAccess::ReadWrite));
    let middle = material
        .physical()
        .start()
        .advance(ByteLength::new(PAGE))
        .unwrap();
    let mut halves = [None, None];
    unsafe { source.split(material.retire(), middle, &mut halves, Fast) }
        .ok()
        .unwrap();
    let [left, right] = halves.map(Option::unwrap);
    assert_eq!(
        [left.initial_access(), right.initial_access()],
        [None, None]
    );

    let mut merged = None;
    unsafe { source.merge(left.retire(), right.retire(), &mut merged, Fast) }
        .ok()
        .unwrap();
    let merged = merged.unwrap();
    assert_eq!(merged.initial_access(), None);
    assert_ne!(merged.id(), id);
    other_revoker.revoke().unwrap();
    other.release().unwrap();
    let receipt = begin_return(unsafe { merged.retire() });
    receipt.finish(Fast).unwrap();
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn ordinary_cell_spending_cannot_publish_a_table_page() {
    use {
        crate::{
            basis::material::{
                CellStorage,
                table::{MaterialError, TableError, publish as publish_table_cell},
            },
            utils::{
                allocator::treaty::{
                    AllocationConstruction, InitialAccess, MappedStorage, RamPurpose,
                },
                sync::treaty::TurnWorkspace,
            },
        },
        metal::memory::mmu::internal::riscv64::format::Format,
    };

    let mut original = None;
    let (source, allowance) = source(&mut original, 8 * PAGE);
    let publish = |space: &'static InitialSpend| {
        let mut spending = None;
        let mut closing = None;
        unsafe {
            space.publish_initial(
                &allowance,
                ByteLength::new(PAGE),
                Alignment::new(PAGE).unwrap(),
                InitialPend {
                    spending: &mut spending,
                    closing: &mut closing,
                },
                Fast,
            )
        }
        .unwrap();
        (spending.unwrap(), closing.unwrap())
    };
    let (spending, closing) = publish(Box::leak(Box::new(InitialSpend::for_cells())));
    let (table_spending, table_closing) =
        publish(Box::leak(Box::new(InitialSpend::for_page_tables())));
    let candidate = |purpose| {
        let request = Request::new(
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            pages(6, 13),
            Some(ATTRIBUTES),
            purpose,
        )
        .unwrap();
        let mut observations = [LookupObservation::EMPTY; 3];
        let mut lookup = source.lookup(request, None, &mut observations).unwrap();
        loop {
            match lookup.step().unwrap() {
                Search::Pending => {}
                Search::Candidate(candidate) => break candidate,
                Search::NoRange => panic!("page available"),
            }
        }
    };
    let before = allowance.balance().unwrap();
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    assert_eq!(
        spending.reserve(candidate(RamPurpose::PageTable), position, Fast),
        Err(PendError::Source(Error::PermitLimit))
    );
    assert_eq!(
        table_spending.reserve(candidate(RamPurpose::Cell), position, Fast),
        Err(PendError::Source(Error::PermitLimit))
    );
    assert_eq!(allowance.balance(), Ok(before));
    let id = spending
        .reserve(candidate(RamPurpose::Cell), position, Fast)
        .unwrap();
    assert_eq!(spending.issue(position, Fast), Ok(id));
    let mut material = None;
    unsafe { position.take(&mut material) }.unwrap();
    let material = material.unwrap();
    let bytes = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
    let physical = material.physical();
    let map = unsafe { MappedRange::new(physical, &mut bytes.0[..PAGE as usize]) }.unwrap();
    let storage = unsafe { MappedStorage::prepare(material, map) }
        .ok()
        .unwrap();

    let mut work = TurnWorkspace::<2>::new();
    let mut plan = work.plan();
    spending.plan_initial_access(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(Fast, |held| {
            spending.initial_access(held, &storage, RamPurpose::Cell)
        })
        .unwrap(),
        Ok(InitialAccess::ReadWrite)
    );

    let cell = Box::leak(Box::new(CellStorage::for_table()));
    let tables = Box::leak(Box::new(
        metal_riscv64::mmu::format::internal(Format::Sv39).root(),
    ));
    let (storage, error) = publish_table_cell(tables, cell, spending, storage, Fast)
        .err()
        .unwrap();
    assert_eq!(
        error,
        TableError::Material(MaterialError::Pend(PendError::Source(Error::PermitLimit)))
    );
    assert_eq!(storage.id(), id);
    assert_eq!(tables.locate(id), Ok(None));

    closing.revoke().unwrap();
    spending.release().unwrap();
    let (material, _) = storage.into_parts();
    let receipt = begin_return(unsafe { material.retire() });
    assert_eq!(receipt.finish(Fast).unwrap().allocation, id);
    receipt.acknowledge().unwrap();
    table_closing.revoke().unwrap();
    table_spending.release().unwrap();
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn ordinary_cell_publication_owns_cleared_material_and_an_independent_holding() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<8>();
        check_ordinary_cell_publication(false, false);
    })
    .join()
    .unwrap();
}

#[test]
fn flat_transfers_original_disposition_and_preserves_preparations() {
    std::thread::spawn(|| {
        // Flat, Cell and preparation; a full pooled Flat path and the
        // separately funded Cell root (holding, Node, Origin, Edge Pool).
        crate::utils::sync::local::supply::<{ 3 + HOLDING_TURNS + 4 }>();
        check_ordinary_cell_publication(true, false);
    })
    .join()
    .unwrap();
}

#[test]
fn flat_maintenance_drains_reopens_and_releases_the_original_round() {
    std::thread::spawn(|| {
        // Flat, Cell, request, and two unaliased depth-four installations.
        crate::utils::sync::local::supply::<{ 3 + 2 * HOLDING_TURNS }>();
        check_ordinary_cell_publication(true, true);
    })
    .join()
    .unwrap();
}

fn check_ordinary_cell_publication(transfer: bool, maintain: bool) {
    use crate::{
        basis::{
            cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
            care::{CareOutcome, CareReceiver, CareRequestState, CareResult, CareSlice, CareZero},
            hold::{self, Phase as FlatPhase},
            material::{
                CarePhase, CellObject, CellPermit, CellReturn, CellStorage, Error as CellError,
                Rights, direct::ByteRequest, grip,
            },
        },
        utils::allocator::treaty::{AllocationConstruction, MappedStorage, RamPurpose},
    };
    use {
        limen_treaty::model::PageOffset,
        metal::model::{ByteOffset, ByteRange, PageCount, PageSize},
    };

    let mut original = None;
    let (source, allowance) = source(&mut original, 8 * PAGE);
    let publish = || {
        let space = Box::leak(Box::new(InitialSpend::for_cells()));
        let mut spending = None;
        let mut closing = None;
        unsafe {
            space.publish_initial(
                &allowance,
                ByteLength::new(PAGE),
                Alignment::new(PAGE).unwrap(),
                InitialPend {
                    spending: &mut spending,
                    closing: &mut closing,
                },
                Fast,
            )
        }
        .unwrap();
        (spending.unwrap(), closing.unwrap())
    };
    let (spending, closing) = publish();
    let (other, other_closing) = publish();
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(6, 13),
        Some(ATTRIBUTES),
        RamPurpose::Cell,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 3];
    let mut lookup = source.lookup(request, None, &mut observations).unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("page available"),
        }
    };
    let before = allowance.balance().unwrap();
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    let id = spending.reserve(candidate, position, Fast).unwrap();
    assert_eq!(spending.issue(position, Fast), Ok(id));
    let mut material = None;
    unsafe { position.take(&mut material) }.unwrap();
    let material = material.unwrap();
    let physical = material.physical();
    let bytes = Box::leak(Box::new(Mapped(
        [MaybeUninit::new(0xa5); 2 * PAGE as usize],
    )));
    let map = unsafe { MappedRange::new(physical, &mut bytes.0[..PAGE as usize]) }.unwrap();
    let material = unsafe { MappedStorage::prepare(material, map) }
        .ok()
        .unwrap();
    let accesses = Box::leak(Box::new(grip::Pool::<2>::new()));
    let cell = Box::leak(Box::new(CellStorage::for_general(accesses).unwrap()));
    let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
    let object_slot: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
    let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));

    let (material, error) = cell.create_private(other, material, Fast).err().unwrap();
    assert_eq!(
        error,
        CellError::Pend(PendError::Source(Error::PermitOrigin))
    );
    assert_eq!(material.id(), id);
    assert_eq!(returning.reservation(), Ok(None));
    assert!(object_slot.returned().unwrap().is_none());
    let (material, mut map) = material.into_parts();
    assert!(
        map.bytes()
            .iter()
            .all(|byte| unsafe { byte.assume_init() } == 0)
    );
    let material = unsafe { MappedStorage::prepare(material, map) }
        .ok()
        .unwrap();
    let private = cell.create_private(spending, material, Fast).ok().unwrap();
    let published = private.id();
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    closing.revoke().unwrap();
    spending.release().unwrap();
    let object = private
        .publish_in(home.directory(), object_slot, returning, Fast)
        .ok()
        .unwrap();
    assert_eq!(returning.reservation(), Ok(Some(published)));
    assert_eq!(returning.observe(), Ok(None));
    let consumer = Box::leak(Box::new(ByteRequest::new()));
    let physical_funding = super::fund_pend_pool::<CellPermit>();
    let grant_slot = Box::leak(Box::new(HoldingSlot::new()));
    let read_request = grip::Spec::for_direct_bytes(consumer, Rights::READ);
    let write_request = grip::Spec::for_direct_bytes(consumer, Rights::READ_WRITE);
    let (physical_grant, revoke_physical) = object
        .issue_access(
            RootSupply::new(physical_funding.supply, grant_slot),
            range,
            write_request,
            Fast,
        )
        .unwrap();
    let first = Box::leak(Box::new(grip::Palm::new()));
    let second = Box::leak(Box::new(grip::Palm::new()));
    let third = Box::leak(Box::new(grip::Palm::new()));
    let half = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE / 2)).unwrap();
    let outside = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE + 1)).unwrap();
    assert_eq!(
        first.prepare(physical_grant, outside, read_request, Fast),
        Err(CellError::Scope)
    );
    assert_eq!(
        first.prepare(
            physical_grant,
            half,
            grip::Spec::for_direct_bytes(consumer, Rights::EXECUTE),
            Fast
        ),
        Err(CellError::Scope)
    );
    let a = first
        .prepare(physical_grant, half, read_request, Fast)
        .unwrap();
    let b = second
        .prepare(physical_grant, range, write_request, Fast)
        .unwrap();
    assert_ne!(a, b);
    assert_eq!(first.observe(), Ok(Some(a)));
    assert_eq!(second.observe(), Ok(Some(b)));
    assert_eq!(
        third.prepare(physical_grant, range, read_request, Fast),
        Err(CellError::Capacity)
    );
    assert_eq!(third.observe(), Ok(None));
    assert_eq!(second.cancel(a, Fast), Err(CellError::Scope));
    first.cancel(a, Fast).unwrap();
    assert_eq!(first.observe(), Ok(None));
    let c = first
        .prepare(physical_grant, half, read_request, Fast)
        .unwrap();
    assert_ne!(c, a);
    assert_eq!(first.cancel(a, Fast), Err(CellError::Scope));
    assert_eq!(first.observe(), Ok(Some(c)));
    assert!(matches!(
        returning.closed_accesses(published),
        Err(CellError::Scope)
    ));
    let mut cursor = if transfer {
        let granule = PageSize::new(PAGE).unwrap();
        let (left, left_issuer, left_delete, left_funding) =
            FundedFlat::publish::<12>(flat_slot::<1>(), PageCount::new(1 << 40), granule);
        let right_slot = flat_slot::<1>();
        let (right, issuer, delete, right_funding) =
            FundedFlat::publish::<12>(right_slot, PageCount::new(2), granule);
        let at = PageOffset::new((1 << 40) - 1);
        let left_window = PageRange::new(at, PageOffset::new(1 << 40)).unwrap();
        let right_at = PageOffset::new(0);
        let right_window = PageRange::new(right_at, PageOffset::new(1)).unwrap();
        let outside_window = PageRange::new(PageOffset::new(1), PageOffset::new(2)).unwrap();
        let (left_hold, _) = left_funding.grant(&left, &left_issuer, left_window, FlatRight::Hold);
        let (left_transfer, revoke_left_transfer) =
            left_funding.grant(&left, &left_issuer, left_window, FlatRight::Transfer);
        let (left_release, revoke_left_release) =
            left_funding.grant(&left, &left_issuer, left_window, FlatRight::Release);
        let (right_hold, _) = right_funding.grant(&right, &issuer, right_window, FlatRight::Hold);
        let (right_transfer, _) =
            right_funding.grant(&right, &issuer, right_window, FlatRight::Transfer);
        let (right_release, _) =
            right_funding.grant(&right, &issuer, right_window, FlatRight::Release);
        let (outside_hold, _) =
            right_funding.grant(&right, &issuer, outside_window, FlatRight::Hold);
        let requests = slot_request();
        let prepare_movement = |source,
                                transfer: HoldingAccess<FlatPermit>,
                                target: &Flat,
                                at,
                                hold: HoldingAccess<FlatPermit>| {
            requests
                .prepare(
                    SlotOperation::transfer(
                        source,
                        transfer.reference(),
                        target.id(),
                        at,
                        hold.reference(),
                    ),
                    Fast,
                )
                .unwrap()
        };
        let prepare_release = |source, release: HoldingAccess<FlatPermit>| {
            requests
                .prepare(
                    SlotOperation::release(source, release.reference(), returning),
                    Fast,
                )
                .unwrap()
        };
        assert_eq!(
            place_shared_cell(
                &left,
                PageOffset::new(1 << 40),
                &object,
                published,
                left_hold
            ),
            Err(hold::Error::Scope)
        );
        assert_eq!(
            place_shared_cell(&left, at, &object, published, left_transfer),
            Err(hold::Error::Scope)
        );
        // HOLD protects the original Cell, publication, prepaid return
        // and request alongside the full independently installed ancestry.
        let mut initial_hold = left_hold;
        for _ in 1..MAX_DEPTH {
            initial_hold = left_funding.derive(&left, &left_issuer, initial_hold).0;
        }
        let initial_hold = left_funding.move_grant(initial_hold);
        let held = place_shared_cell(&left, at, &object, published, initial_hold).unwrap();
        let pending_offer = maintain.then(|| {
            let (current, _) =
                left_funding.grant(&left, &left_issuer, left_window, FlatRight::Maintain);
            let (successor, _) =
                left_funding.grant(&left, &left_issuer, left_window, FlatRight::Maintain);
            let request = Box::leak(Box::new(CareRequest::new()));
            let ticket = left
                .prepare_maintenance(
                    held,
                    CareMode::ReadOnly,
                    current,
                    successor.reference(),
                    request,
                    Fast,
                )
                .unwrap();
            left.accept_maintenance(held, ticket, successor, Fast)
                .unwrap();
            (ticket, current, successor)
        });
        assert_eq!(left.inspect(at).unwrap().unwrap().physical, physical);
        assert_eq!(left.inspect(PageOffset::new(0)), Ok(None));
        assert_eq!(returning.reservation(), Ok(Some(published)));
        assert_eq!(
            place_shared_cell(&left, at, &object, published, left_hold),
            Err(hold::Error::Cell(CellError::Access))
        );
        let denied = prepare_movement(held, left_transfer, &right, right_at, outside_hold);
        assert_eq!(
            left.transfer(
                held,
                &right,
                right_at,
                left_transfer,
                outside_hold,
                denied,
                Fast
            ),
            Err(hold::Error::Scope)
        );
        assert_eq!(left.inspect(at).unwrap().unwrap().held, held);
        assert_eq!(right.inspect(right_at), Ok(None));
        denied.cancel().unwrap();
        let movement = prepare_movement(held, left_transfer, &right, right_at, right_hold);
        let next = left
            .transfer(
                held,
                &right,
                right_at,
                left_transfer,
                right_hold,
                movement,
                Fast,
            )
            .unwrap();
        let moved_receipt = movement.receipt().unwrap().unwrap();
        assert_eq!(moved_receipt.result, SlotResult::Transferred(next));
        revoke_left_transfer.revoke().unwrap();
        assert_eq!(
            left.transfer(
                held,
                &right,
                right_at,
                left_transfer,
                right_hold,
                movement,
                Fast
            ),
            Ok(next)
        );
        assert_eq!(denied.acknowledge(moved_receipt), Err(hold::Error::Gone));
        movement.acknowledge(moved_receipt).unwrap();
        assert_eq!(movement.receipt(), Err(hold::Error::Gone));
        assert_eq!(left.inspect(at), Ok(None));
        assert_eq!(
            right.inspect(PageOffset::new(0)).unwrap().unwrap().cell,
            published
        );
        assert_eq!(first.observe(), Ok(Some(c)));
        assert_eq!(second.observe(), Ok(Some(b)));
        if let Some((ticket, current, successor)) = pending_offer {
            assert_eq!(
                left.begin_maintenance(held, ticket, current, Fast),
                Err(hold::Error::Gone)
            );
            let (new_current, _) =
                right_funding.grant(&right, &issuer, right_window, FlatRight::Maintain);
            assert_eq!(
                right.begin_maintenance(next, ticket, new_current, Fast),
                Err(hold::Error::Scope)
            );
            assert_eq!(ticket.observe(), Ok(CareRequestState::Consented));
            crate::basis::care::cancel_maintenance_offer(ticket, current).unwrap();
            left_funding.release(current);
            left_funding.release(successor);
            right_funding.release(new_current);
        }
        let stale = prepare_release(held, left_release);
        assert_eq!(
            left.release(held, returning, left_release, stale, Fast),
            Err(hold::Error::Gone)
        );
        stale.cancel().unwrap();
        if maintain {
            let window = PageRange::new(PageOffset::new(0), PageOffset::new(1)).unwrap();
            let outside_window = PageRange::new(PageOffset::new(1), PageOffset::new(2)).unwrap();
            // Initial and successor have disjoint depth-four chains, with
            // distinct placement locks. Reserve and successor share ancestors.
            let (initial_root, _) =
                right_funding.grant(&right, &issuer, window, FlatRight::Maintain);
            let (initial_child, _) = right_funding.derive(&right, &issuer, initial_root);
            let (initial_parent, _) = right_funding.derive(&right, &issuer, initial_child);
            let (initial, revoke_initial) = right_funding.derive(&right, &issuer, initial_parent);
            let initial = right_funding.move_grant(initial);
            let (shared_root, _) =
                right_funding.grant(&right, &issuer, window, FlatRight::Maintain);
            let (shared_child, _) = right_funding.derive(&right, &issuer, shared_root);
            let (shared_parent, _) = right_funding.derive(&right, &issuer, shared_child);
            let (successor, revoke_successor) =
                right_funding.derive(&right, &issuer, shared_parent);
            let successor = right_funding.move_grant(successor);
            let (reserve, _) = right_funding.derive(&right, &issuer, shared_parent);
            let release = right_release;
            let (outside_control, _) =
                right_funding.grant(&right, &issuer, outside_window, FlatRight::Maintain);
            let request = Box::leak(Box::new(CareRequest::new()));
            assert_eq!(
                right.prepare_maintenance(
                    next,
                    CareMode::ReadWrite,
                    outside_control,
                    successor.reference(),
                    request,
                    Fast,
                ),
                Err(hold::Error::Scope)
            );
            assert_eq!(
                right.prepare_maintenance(
                    next,
                    CareMode::ReadWrite,
                    release,
                    successor.reference(),
                    request,
                    Fast,
                ),
                Err(hold::Error::Scope)
            );
            let (retired, retire_successor) = right_funding.derive(&right, &issuer, shared_parent);
            let challenged = right
                .prepare_maintenance(
                    next,
                    CareMode::ReadWrite,
                    initial,
                    retired.reference(),
                    request,
                    Fast,
                )
                .unwrap();
            right
                .accept_maintenance(next, challenged, retired, Fast)
                .unwrap();
            // Moving the exact same Pend cannot move the successor's consent.
            let retired = right_funding.move_grant(retired);
            assert_eq!(
                right.begin_maintenance(next, challenged, initial, Fast),
                Err(hold::Error::Pend(PendError::Exhausted))
            );
            assert_eq!(challenged.observe(), Ok(CareRequestState::Consented));
            crate::basis::care::cancel_maintenance_offer(challenged, initial).unwrap();
            let challenged = right
                .prepare_maintenance(
                    next,
                    CareMode::ReadWrite,
                    initial,
                    retired.reference(),
                    request,
                    Fast,
                )
                .unwrap();
            right
                .accept_maintenance(next, challenged, retired, Fast)
                .unwrap();
            retire_successor.revoke().unwrap();
            assert_eq!(
                right.begin_maintenance(next, challenged, initial, Fast),
                Err(hold::Error::Pend(PendError::Revoked))
            );
            assert_eq!(challenged.observe(), Ok(CareRequestState::Consented));
            assert_eq!(first.observe(), Ok(Some(c)));
            assert_eq!(second.observe(), Ok(Some(b)));
            crate::basis::care::cancel_maintenance_offer(challenged, initial).unwrap();
            right_funding.release(retired);

            let ticket = right
                .prepare_maintenance(
                    next,
                    CareMode::ReadWrite,
                    initial,
                    successor.reference(),
                    request,
                    Fast,
                )
                .unwrap();
            assert_eq!(ticket.observe(), Ok(CareRequestState::Offered));
            assert_eq!(
                right.begin_maintenance(next, ticket, initial, Fast),
                Err(hold::Error::Conflict)
            );
            assert_eq!(
                right.accept_maintenance(next, ticket, reserve, Fast),
                Err(hold::Error::Scope)
            );
            right
                .accept_maintenance(next, ticket, successor, Fast)
                .unwrap();
            let round = right
                .begin_maintenance(next, ticket, initial, Fast)
                .unwrap();
            assert_eq!(
                right.maintenance_phase(next, round, Fast),
                Ok(CarePhase::Draining { next: 0 })
            );
            assert_eq!(
                right.begin_maintenance(next, ticket, initial, Fast),
                Err(hold::Error::Conflict)
            );
            revoke_initial.revoke().unwrap();
            right
                .takeover_maintenance(next, round, ticket, successor, Fast)
                .unwrap();
            assert_eq!(ticket.takeover_recorded(), Ok(true));
            assert_eq!(
                right.takeover_maintenance(next, round, ticket, successor, Fast),
                Err(hold::Error::Scope)
            );
            assert_eq!(
                third.prepare(physical_grant, range, read_request, Fast),
                Err(CellError::Shut)
            );
            let blocked_transfer = prepare_movement(next, right_transfer, &left, at, left_hold);
            assert_eq!(
                right.transfer(
                    next,
                    &left,
                    at,
                    right_transfer,
                    left_hold,
                    blocked_transfer,
                    Fast
                ),
                Err(hold::Error::Cell(CellError::Shut))
            );
            blocked_transfer.cancel().unwrap();
            let blocked_release = prepare_release(next, release);
            assert_eq!(
                right.release(next, returning, release, blocked_release, Fast),
                Err(hold::Error::Cell(CellError::Shut))
            );
            blocked_release.cancel().unwrap();
            assert_eq!(
                right.open_maintained(next, round, None, ticket, successor, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(
                right.release_maintained(
                    next, round, None, ticket, successor, release, returning, Fast
                ),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, round, Fast) },
                Ok(CarePhase::Draining { next: 0 })
            );
            let mut cursor = right.maintenance_accesses(next, round, Fast).unwrap();
            assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
            assert_eq!(first.observe(), Ok(None));
            assert_eq!(second.observe(), Ok(Some(b)));
            // Reacquiring the worker cursor does not restart its actual
            // persistent progress or skip a still-live original access.
            let mut resumed = right.maintenance_accesses(next, round, Fast).unwrap();
            assert_eq!(
                right.maintenance_phase(next, round, Fast),
                Ok(CarePhase::Draining { next: 1 })
            );
            assert_eq!(resumed.advance(Fast), Ok(grip::Step::More));
            assert_eq!(second.observe(), Ok(None));
            assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
            assert_eq!(
                unsafe { right.advance_maintenance(next, round, Fast) },
                Ok(CarePhase::Synchronizing { after: None })
            );
            assert_eq!(
                right.open_maintained(next, round, None, ticket, successor, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, round, Fast) },
                Ok(CarePhase::Quiescent { after: None })
            );
            assert_eq!(returning.observe(), Ok(None));
            let work: &'static CareZero = Box::leak(Box::new(CareZero::new()));
            let other_work: &'static CareZero = Box::leak(Box::new(CareZero::new()));
            let zero_slot = Box::leak(Box::new(HoldingSlot::new()));
            let other_slot = Box::leak(Box::new(HoldingSlot::new()));
            let (zero_grant, _) = object
                .issue_access(
                    RootSupply::new(physical_funding.supply, zero_slot),
                    half,
                    work.access_request(round),
                    Fast,
                )
                .unwrap();
            let (other_grant, _) = object
                .issue_access(
                    RootSupply::new(physical_funding.supply, other_slot),
                    half,
                    other_work.access_request(round),
                    Fast,
                )
                .unwrap();
            let zero = |round, after, range, authority| CareSlice {
                held: next,
                round,
                after,
                control: successor,
                authority,
                range,
            };
            let outside = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(PAGE + 1)).unwrap();
            assert_eq!(
                work.prepare(&right, zero(round, None, outside, zero_grant), Fast),
                Err(hold::Error::Cell(CellError::Scope))
            );
            assert_eq!(work.observe(), Ok(None));
            let canceled = work
                .prepare(&right, zero(round, None, half, zero_grant), Fast)
                .unwrap();
            assert_eq!(work.observe(), Ok(Some(canceled)));
            // Both grants cover this Holding. Only the current controller
            // reaches the check for an attached receiver.
            assert_eq!(
                right.open_maintained(next, round, None, ticket, reserve, Fast),
                Err(hold::Error::Scope)
            );
            assert_eq!(
                right.open_maintained(next, round, None, ticket, successor, Fast),
                Err(hold::Error::Conflict)
            );
            assert_eq!(ticket.observe(), Ok(CareRequestState::Active(round)));
            // A correct grip::Id is not authority to settle another Holding.
            assert_eq!(
                work.cancel(&left, held, round, canceled, Fast),
                Err(hold::Error::Scope)
            );
            assert_eq!(work.observe(), Ok(Some(canceled)));
            assert_eq!(
                right.maintenance_phase(next, round, Fast),
                Ok(CarePhase::Accessing { access: canceled })
            );
            assert_eq!(
                other_work.prepare(&right, zero(round, None, half, other_grant), Fast),
                Err(hold::Error::Conflict)
            );
            other_grant.release().unwrap();
            physical_funding
                .root(&object, other_grant.pend_id())
                .reclaim(Fast)
                .unwrap();
            assert_eq!(unsafe { work.clear(canceled) }, Err(hold::Error::Conflict));
            assert_eq!(
                work.finish(&right, next, round, canceled, Fast),
                Err(hold::Error::Conflict)
            );
            work.cancel(&right, next, round, canceled, Fast).unwrap();
            assert_eq!(work.observe(), Ok(None));
            assert_eq!(work.receipt(canceled), Ok(Some(CareOutcome::Cancelled)));
            assert_eq!(
                work.cancel(&left, held, round, canceled, Fast),
                Err(hold::Error::Scope)
            );
            work.cancel(&right, next, round, canceled, Fast).unwrap();
            assert_eq!(
                right.maintenance_phase(next, round, Fast),
                Ok(CarePhase::Synchronizing {
                    after: Some(canceled)
                })
            );
            assert_eq!(
                right.open_maintained(next, round, Some(canceled), ticket, successor, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, round, Fast) },
                Ok(CarePhase::Quiescent {
                    after: Some(canceled)
                })
            );
            assert_eq!(
                work.prepare(&right, zero(round, Some(canceled), half, zero_grant), Fast),
                Err(hold::Error::Conflict)
            );
            work.acknowledge(canceled).unwrap();
            assert_eq!(
                work.prepare(&right, zero(round, None, half, zero_grant), Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            let cleared = work
                .prepare(&right, zero(round, Some(canceled), half, zero_grant), Fast)
                .unwrap();
            assert_ne!(cleared, canceled);
            assert_eq!(
                right
                    .maintenance_receiver(next, round, canceled, Fast)
                    .err(),
                Some(hold::Error::Cell(CellError::Scope))
            );
            assert_eq!(
                work.accept(&right, next, round, canceled, successor, Fast),
                Err(hold::Error::Scope)
            );
            work.accept(&right, next, round, cleared, successor, Fast)
                .unwrap();
            assert_eq!(
                work.cancel(&right, next, round, cleared, Fast),
                Err(hold::Error::Conflict)
            );
            assert_eq!(
                work.finish(&right, next, round, cleared, Fast),
                Err(hold::Error::Conflict)
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, round, Fast) },
                Ok(CarePhase::Accessing { access: cleared })
            );
            unsafe { work.clear(cleared) }.unwrap();
            unsafe { work.clear(cleared) }.unwrap();
            work.finish(&right, next, round, cleared, Fast).unwrap();
            assert_eq!(work.observe(), Ok(None));
            assert_eq!(
                unsafe { right.advance_maintenance(next, round, Fast) },
                Ok(CarePhase::Quiescent {
                    after: Some(cleared)
                })
            );
            assert_eq!(
                right.open_maintained(next, round, Some(canceled), ticket, successor, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            right
                .open_maintained(next, round, Some(cleared), ticket, successor, Fast)
                .unwrap();
            let CareRequestState::Done(opened) = ticket.observe().unwrap() else {
                panic!("durable open result");
            };
            assert_eq!(opened.result, CareResult::Opened);
            assert!(opened.taken_over);
            assert_eq!(opened.after, Some(cleared));
            assert_eq!(work.receipt(cleared), Ok(Some(CareOutcome::Completed)));
            work.finish(&right, next, round, cleared, Fast).unwrap();
            ticket.acknowledge(opened).unwrap();
            work.acknowledge(cleared).unwrap();
            zero_grant.release().unwrap();
            physical_funding
                .root(&object, zero_grant.pend_id())
                .reclaim(Fast)
                .unwrap();
            assert_eq!(
                right.inspect(PageOffset::new(0)).unwrap().unwrap().held,
                next
            );
            assert_eq!(cursor.advance(Fast), Err(CellError::Scope));
            let read = first
                .prepare(physical_grant, half, read_request, Fast)
                .unwrap();
            let write = second
                .prepare(physical_grant, range, write_request, Fast)
                .unwrap();
            assert_ne!(read, c);
            assert_ne!(write, b);

            let (final_ticket, final_round) = begin_flat_maintenance(
                &right,
                next,
                CareMode::ReadOnly,
                successor,
                reserve,
                request,
            );
            assert_ne!(round, final_round);
            assert_eq!(cursor.advance(Fast), Err(CellError::Scope));
            assert_eq!(
                right.open_maintained(next, round, None, ticket, successor, Fast),
                Err(hold::Error::Scope)
            );
            let mut final_cursor = right.maintenance_accesses(next, final_round, Fast).unwrap();
            assert_eq!(final_cursor.advance(Fast), Ok(grip::Step::More));
            assert_eq!(final_cursor.advance(Fast), Ok(grip::Step::More));
            assert_eq!(final_cursor.advance(Fast), Ok(grip::Step::End));
            assert_eq!(
                unsafe { right.advance_maintenance(next, final_round, Fast) },
                Ok(CarePhase::Synchronizing { after: None })
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, final_round, Fast) },
                Ok(CarePhase::Quiescent { after: None })
            );
            let (read_only_grant, _) = object
                .issue_access(
                    RootSupply::new(physical_funding.supply, zero_slot),
                    half,
                    work.access_request(final_round),
                    Fast,
                )
                .unwrap();
            assert_eq!(
                work.prepare(&right, zero(final_round, None, half, read_only_grant), Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(work.observe(), Ok(None));
            read_only_grant.release().unwrap();
            physical_funding
                .root(&object, read_only_grant.pend_id())
                .reclaim(Fast)
                .unwrap();
            right
                .open_maintained(next, final_round, None, final_ticket, successor, Fast)
                .unwrap();
            // The original direct grant must still be live at acceptance,
            // not just at preparation. Revocation cannot erase the
            // maintenance receiver or its original pending boundary.
            let CareRequestState::Done(final_receipt) = final_ticket.observe().unwrap() else {
                panic!("read-only maintenance result");
            };
            final_ticket.acknowledge(final_receipt).unwrap();
            let (revoked_ticket, revoked_round) = begin_flat_maintenance(
                &right,
                next,
                CareMode::ReadWrite,
                successor,
                reserve,
                request,
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, revoked_round, Fast) },
                Ok(CarePhase::Synchronizing { after: None })
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, revoked_round, Fast) },
                Ok(CarePhase::Quiescent { after: None })
            );
            let (revoked_grant, revoke_zero) = object
                .issue_access(
                    RootSupply::new(physical_funding.supply, zero_slot),
                    half,
                    work.access_request(revoked_round),
                    Fast,
                )
                .unwrap();
            let revoked = work
                .prepare(&right, zero(revoked_round, None, half, revoked_grant), Fast)
                .unwrap();
            assert_ne!(revoked, cleared);
            for (old_round, access) in [(round, revoked), (revoked_round, cleared)] {
                assert_eq!(
                    right
                        .maintenance_receiver(next, old_round, access, Fast)
                        .err(),
                    Some(hold::Error::Cell(CellError::Scope))
                );
            }
            assert_eq!(work.observe(), Ok(Some(revoked)));
            revoke_zero.revoke().unwrap();
            assert_eq!(
                work.accept(&right, next, revoked_round, revoked, successor, Fast),
                Err(hold::Error::Cell(CellError::Pend(PendError::Revoked)))
            );
            assert_eq!(work.observe(), Ok(Some(revoked)));
            revoke_successor.revoke().unwrap();
            assert_eq!(
                work.accept(&right, next, revoked_round, revoked, successor, Fast),
                Err(hold::Error::Pend(PendError::Revoked))
            );
            assert_eq!(
                right.takeover_maintenance(next, revoked_round, revoked_ticket, reserve, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(revoked_ticket.takeover_recorded(), Ok(false));
            right.begin_delete(delete, Fast).unwrap();
            assert_eq!(
                right.advance_retirement(delete, Fast),
                Err(hold::Error::Cell(CellError::Access))
            );
            let recovery = right.retirement_maintenance(delete, Fast).unwrap().unwrap();
            assert_eq!(recovery.held, next);
            assert_eq!(recovery.round, revoked_round);
            assert_eq!(recovery.phase, CarePhase::Accessing { access: revoked });
            let recovered = recovery.receiver.unwrap();
            assert_eq!(recovered.recover(revoked, Fast), Ok(CareOutcome::Cancelled));
            assert_eq!(
                right.maintenance_phase(next, revoked_round, Fast),
                Ok(CarePhase::Synchronizing {
                    after: Some(revoked)
                })
            );
            let CareReceiver::Zero(resident) = recovered else {
                panic!("exact resident zero receiver");
            };
            assert!(core::ptr::eq(resident, work));
            resident
                .cancel(&right, next, revoked_round, revoked, Fast)
                .unwrap();
            right
                .takeover_maintenance(next, revoked_round, revoked_ticket, reserve, Fast)
                .unwrap();
            assert_eq!(revoked_ticket.takeover_recorded(), Ok(true));
            assert_eq!(
                right.takeover_maintenance(next, revoked_round, revoked_ticket, reserve, Fast),
                Err(hold::Error::Scope)
            );
            assert_eq!(
                unsafe { right.advance_maintenance(next, revoked_round, Fast) },
                Ok(CarePhase::Quiescent {
                    after: Some(revoked)
                })
            );
            right_funding.release(reserve);
            right_funding.release(release);
            assert_eq!(
                right.open_maintained(
                    next,
                    revoked_round,
                    Some(revoked),
                    revoked_ticket,
                    reserve,
                    Fast
                ),
                Err(hold::Error::Shut)
            );
            assert_eq!(
                right.advance_retirement(delete, Fast),
                Ok(hold::RetirementProgress::OriginalReturn(published))
            );
            let CareRequestState::Done(released) = revoked_ticket.observe().unwrap() else {
                panic!("durable release result after Holding removal");
            };
            assert_eq!(released.result, CareResult::Released);
            assert_eq!(released.after, Some(revoked));
            assert!(released.taken_over);
            assert_eq!(work.receipt(revoked), Ok(Some(CareOutcome::Cancelled)));
            work.cancel(&right, next, revoked_round, revoked, Fast)
                .unwrap();
            work.acknowledge(revoked).unwrap();
            revoked_grant.release().unwrap();
            physical_funding
                .root(&object, revoked_grant.pend_id())
                .reclaim(Fast)
                .unwrap();
            revoked_ticket.acknowledge(released).unwrap();
            assert_eq!(final_cursor.advance(Fast), Err(CellError::Scope));
        } else {
            let (mut select, _) = right_funding.grant(
                &right,
                &issuer,
                PageRange::new(PageOffset::new(0), PageOffset::new(1)).unwrap(),
                FlatRight::Select,
            );
            // The full ancestry and a separate holding position must fit
            // alongside the Flat, Cell, physical grant and access receiver.
            for _ in 1..MAX_DEPTH {
                select = right_funding.derive(&right, &issuer, select).0;
            }
            let select = right_funding.move_grant(select);
            right.begin_delete(delete, Fast).unwrap();
            first.cancel(c, Fast).unwrap();
            let selected = right
                .select_shared(
                    next,
                    select,
                    physical_grant,
                    half,
                    read_request,
                    first,
                    Fast,
                )
                .unwrap();
            let request = prepare_movement(next, right_transfer, &left, at, left_hold);
            let moved = right
                .transfer(next, &left, at, right_transfer, left_hold, request, Fast)
                .unwrap();
            let receipt = request.receipt().unwrap().unwrap();
            assert_eq!(receipt.result, SlotResult::Transferred(moved));
            request.acknowledge(receipt).unwrap();
            assert_eq!(first.observe(), Ok(Some(selected)));
            assert_eq!(
                right.select_shared(
                    next,
                    select,
                    physical_grant,
                    half,
                    read_request,
                    third,
                    Fast
                ),
                Err(hold::Error::Gone)
            );
            assert_ne!(moved, held);
            let stale = prepare_release(held, left_release);
            assert_eq!(
                left.release(held, returning, left_release, stale, Fast),
                Err(hold::Error::Gone)
            );
            stale.cancel().unwrap();
            let request = prepare_release(moved, left_release);
            let wrong_return = Box::leak(Box::new(CellReturn::new()));
            assert_eq!(
                left.release(moved, wrong_return, left_release, request, Fast),
                Err(hold::Error::Scope)
            );
            left.release(moved, returning, left_release, request, Fast)
                .unwrap();
            let receipt = request.receipt().unwrap().unwrap();
            assert_eq!(
                receipt.result,
                SlotResult::Released {
                    held: moved,
                    cell: published
                }
            );
            revoke_left_release.revoke().unwrap();
            left.release(moved, returning, left_release, request, Fast)
                .unwrap();
            assert_eq!(wrong_return.observe(), Ok(None));
            assert_eq!(returning.observe(), Ok(Some(published)));
            request.acknowledge(receipt).unwrap();
        }
        assert_eq!(
            right.advance_retirement(delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        assert_eq!(right.phase(), Ok(FlatPhase::Retired));
        let receipt = delete.receipt().unwrap().expect("durable Flat retirement");
        let (reopened, _, successor_delete, successor_funding) =
            FundedFlat::publish::<12>(right_slot, PageCount::new(2), granule);
        assert_ne!(reopened.id(), right.id());
        assert_eq!(right.phase(), Err(hold::Error::Gone));
        assert_eq!(delete.receipt(), Ok(Some(receipt)));
        assert_eq!(reopened.begin_delete(delete, Fast), Err(hold::Error::Scope));
        reopened.begin_delete(successor_delete, Fast).unwrap();
        assert_eq!(
            reopened.advance_retirement(successor_delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        let next_receipt = successor_delete.receipt().unwrap().unwrap();
        successor_delete.acknowledge(next_receipt, Fast).unwrap();
        successor_funding.finish();
        // The Flat's own terminal receipt does not retain the original
        // prepaid Cell return. It can settle before the physical refund.
        assert_eq!(delete.receiver().observe(), Ok(None));
        delete.acknowledge(receipt, Fast).unwrap();
        left.begin_delete(left_delete, Fast).unwrap();
        assert_eq!(
            left.advance_retirement(left_delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        left_delete
            .acknowledge(left_delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        left_funding.finish();
        right_funding.finish();
        assert_eq!(returning.observe(), Ok(Some(published)));
        assert_eq!(
            third.prepare(physical_grant, range, read_request, Fast),
            Err(CellError::Shut)
        );
        revoke_physical.revoke().unwrap();
        returning.closed_accesses(published).unwrap()
    } else {
        // Local custody returns after the original publication drains.
        // Unaccepted preparations do not keep the Root active.
        revoke_physical.revoke().unwrap();
        object.revoke(Fast).unwrap();
        assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = object_slot.returned().unwrap().unwrap();
        let custody = returned.take().unwrap();
        assert_eq!(custody.id(), published);
        custody.release(Fast).ok().unwrap();
        returning.closed_accesses(published).unwrap()
    };
    assert_eq!(
        third.prepare(physical_grant, range, read_request, Fast),
        Err(CellError::Pend(PendError::Revoked))
    );
    assert_eq!(returning.observe(), Ok(Some(published)));
    physical_grant.release().unwrap();
    assert_eq!(
        third.prepare(physical_grant, range, read_request, Fast),
        Err(CellError::Pend(PendError::Exhausted))
    );
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        before.occupied().get() + PAGE
    );
    if transfer {
        object.revoke(Fast).unwrap();
        assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = object_slot.returned().unwrap().unwrap();
        let custody = returned.take().unwrap();
        assert_eq!(custody.id(), published);
        assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
    }
    let returned = object_slot.returned().unwrap().unwrap();
    // Root retention and actual material are independent. Pending preparations
    // remain discoverable after the original Root retires.
    assert!(returned.retire(Fast).is_err());
    physical_funding
        .root(&object, physical_grant.pend_id())
        .reclaim(Fast)
        .unwrap();
    returned.retire(Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let mut retired = None;
    let retire = |retired: &mut Option<_>| {
        unsafe { returning.retire(published, retired, Fast) }.map_err(hold::Error::from)
    };
    if !maintain {
        assert_eq!(
            retire(&mut retired),
            Err(hold::Error::Cell(CellError::Access))
        );
        assert!(retired.is_none());
        // A bounded pass cancels through the original live preparation
        // receivers even after their source holding was revoked and released.
        assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
        assert_eq!(first.observe(), Ok(None));
        assert_eq!(second.observe(), Ok(Some(b)));
        assert_eq!(
            retire(&mut retired),
            Err(hold::Error::Cell(CellError::Access))
        );
        assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
        assert_eq!(second.observe(), Ok(None));
    } else {
        // The exact maintained exit has already drained both original
        // preparations. Permanent closure has a new empty discovery pass.
        assert_eq!(first.observe(), Ok(None));
        assert_eq!(second.observe(), Ok(None));
        assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
        assert_eq!(cursor.advance(Fast), Ok(grip::Step::More));
    }
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    assert_eq!(cursor.advance(Fast), Ok(grip::Step::End));
    retire(&mut retired).unwrap();
    assert_eq!(returning.observe(), Ok(None));
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(cursor.advance(Fast), Err(CellError::Scope));
    assert!(
        third
            .prepare(physical_grant, range, read_request, Fast)
            .is_err()
    );
    let receipt = begin_return(retired.take().unwrap());
    let refunded = receipt.finish(Fast).unwrap();
    assert_eq!(refunded.allocation, id);
    assert_eq!(refunded.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    other_closing.revoke().unwrap();
    other.release().unwrap();
    physical_funding.finish();
}

#[test]
fn closing_the_allowance_rejects_first_cell_publication_and_retains_the_allocation() {
    use {
        crate::{
            basis::material::{
                CellStorage,
                table::{MaterialError, TableError, publish as publish_table_cell},
            },
            utils::allocator::treaty::{
                AllocationConstruction, MappedStorage, RamPurpose::PageTable,
            },
        },
        metal::memory::mmu::internal::riscv64::format::Format,
    };

    let mut original = None;
    let (source, allowance) = source(&mut original, 8 * PAGE);
    let space = Box::leak(Box::new(InitialSpend::for_page_tables()));
    let mut spending = None;
    let mut closing = None;
    unsafe {
        space.publish_initial(
            &allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(6, 13),
        Some(ATTRIBUTES),
        PageTable,
    )
    .unwrap();
    let mut observations = [LookupObservation::EMPTY; 3];
    let mut lookup = source.lookup(request, None, &mut observations).unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::Candidate(candidate) => break candidate,
            Search::NoRange => panic!("page available"),
        }
    };
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    let id = spending.reserve(candidate, position, Fast).unwrap();
    assert_eq!(spending.issue(position, Fast), Ok(id));
    let mut material = None;
    unsafe { position.take(&mut material) }.unwrap();
    let material = material.unwrap();
    allowance.shut(Some(material.region()), Fast).unwrap();

    let bytes = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
    let physical = material.physical();
    let map = unsafe { MappedRange::new(physical, &mut bytes.0[..PAGE as usize]) }.unwrap();
    let storage = unsafe { MappedStorage::prepare(material, map) }
        .ok()
        .unwrap();
    let cell = Box::leak(Box::new(CellStorage::for_table()));
    let tables = Box::leak(Box::new(
        metal_riscv64::mmu::format::internal(Format::Sv39).root(),
    ));
    let (storage, error) = publish_table_cell(tables, cell, spending, storage, Fast)
        .err()
        .unwrap();
    assert_eq!(
        error,
        TableError::Material(MaterialError::Pend(PendError::Source(Error::Shut)))
    );
    assert_eq!(storage.id(), id);
    let (material, _) = storage.into_parts();
    let receipt = begin_return(unsafe { material.retire() });
    assert_eq!(receipt.finish(Fast).unwrap().allocation, id);
    receipt.acknowledge().unwrap();
}

#[test]
fn reserve_and_revocation_order_the_original_holding() {
    use crate::utils::allocator::treaty::AllocationConstruction;
    use std::{sync::Barrier, thread};

    let mut initial = None;
    let (source, allowance) = source(&mut initial, 8 * PAGE);
    let (spending, revoker) = metadata_spending(&allowance);
    let candidate = metadata_candidate(source);
    let construction = &*Box::leak(Box::new(AllocationConstruction::new()));
    let before = allowance.balance().unwrap();
    let start = Barrier::new(2);
    let reserved = thread::scope(|scope| {
        let closing = scope.spawn(|| {
            start.wait();
            revoker.revoke()
        });
        start.wait();
        let reserved = spending.reserve(candidate, construction, Slow);
        assert_eq!(closing.join().unwrap(), Ok(()));
        reserved
    });
    assert_eq!(revoker.revoked(), Ok(true));
    match reserved {
        Ok(_) => {
            let balance = allowance.balance().unwrap();
            assert_eq!(balance.reserved().get(), before.reserved().get() + PAGE);
            assert_eq!(balance.occupied().get(), before.occupied().get());
            assert_eq!(spending.issue(construction, Slow), Err(PendError::Revoked));
        }
        Err(PendError::Revoked) => assert_eq!(allowance.balance(), Ok(before)),
        unexpected => panic!("unsettled reserve/revoke race: {unexpected:?}"),
    }
    construction.shut().unwrap();
    assert_eq!(construction.cancel(Slow), Ok(()));
    assert_eq!(construction.cancel(Slow), Ok(()));
    assert_eq!(allowance.balance(), Ok(before));
    assert_eq!(metadata_candidate(source).physical(), candidate.physical());
}

#[test]
fn issue_and_allowance_shut_order_the_same_charge() {
    use crate::utils::allocator::treaty::AllocationConstruction;
    use std::{sync::Barrier, thread};

    let mut initial = None;
    let (source, allowance) = source(&mut initial, 8 * PAGE);
    let (spending, _) = metadata_spending(&allowance);
    let candidate = metadata_candidate(source);
    let construction = &*Box::leak(Box::new(AllocationConstruction::new()));
    let before = allowance.balance().unwrap();
    let reserved = spending.reserve(candidate, construction, Slow).unwrap();
    let start = Barrier::new(2);
    let issued = thread::scope(|scope| {
        let closing = scope.spawn(|| {
            start.wait();
            allowance.shut(Some(candidate.region()), Slow)
        });
        start.wait();
        let issued = spending.issue(construction, Slow);
        assert_eq!(closing.join().unwrap(), Ok(()));
        issued
    });

    match issued {
        Ok(id) => {
            assert_eq!(id, reserved);
            let mut material = None;
            unsafe { construction.take(&mut material) }.unwrap();
            let receipt = begin_return(unsafe { material.unwrap().retire() });
            assert_eq!(receipt.finish(Slow).unwrap().allocation, id);
        }
        Err(PendError::Source(Error::Shut)) => {
            construction.shut().unwrap();
            construction.cancel(Slow).unwrap();
        }
        unexpected => panic!("unsettled issue/shut race: {unexpected:?}"),
    }
    let balance = allowance.balance().unwrap();
    assert_eq!(balance.reserved().get(), 0);
    assert_eq!(balance.occupied().get(), before.occupied().get());
    assert_eq!(balance.available().get(), 0);
    let capacity = initial_capacity(source);
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((capacity, capacity - before.occupied().get()))
    );
}

#[test]
fn issue_and_cancellation_have_one_winner() {
    use crate::utils::allocator::treaty::AllocationConstruction;
    use std::{sync::Barrier, thread};

    let mut initial = None;
    let (source, allowance) = source(&mut initial, 8 * PAGE);
    let (spending, _) = metadata_spending(&allowance);
    let construction = &*Box::leak(Box::new(AllocationConstruction::new()));
    let before = allowance.balance().unwrap();
    let reserved = spending
        .reserve(metadata_candidate(source), construction, Slow)
        .unwrap();
    let start = Barrier::new(2);
    let (issued, cancelled) = thread::scope(|scope| {
        let cancellation = scope.spawn(|| {
            start.wait();
            construction.shut()?;
            construction.cancel(Slow)
        });
        start.wait();
        let issued = spending.issue(construction, Slow);
        (issued, cancellation.join().unwrap())
    });

    match (issued, cancelled) {
        (Ok(id), Err(Error::Receiver)) => {
            assert_eq!(id, reserved);
            let mut material = None;
            unsafe { construction.take(&mut material) }.unwrap();
            let receipt = begin_return(unsafe { material.unwrap().retire() });
            assert_eq!(receipt.finish(Slow).unwrap().allocation, id);
        }
        (Err(PendError::Source(Error::Receiver)), Ok(())) => {
            assert_eq!(construction.cancel(Slow), Ok(()));
        }
        unexpected => panic!("unsettled issue/cancel race: {unexpected:?}"),
    }
    assert_eq!(allowance.balance(), Ok(before));
}

#[test]
fn rejects_invalid_geometry_and_receivers_before_consuming_the_root() {
    bootstrap(|regions, mapping| {
        let mut initial = None;
        let mut allowance = None;
        let input = &mut [Initial::new(pages(3, 5), &mut initial)];
        assert_eq!(
            unsafe { regions.allocator(mapping, CONFIG, 3 * PAGE, &mut allowance, input) }.err(),
            Some(Error::Range)
        );
        assert!(mapping.is_some() && initial.is_none() && allowance.is_none());
        assert_eq!(regions.entries().next().unwrap().physical, pages(0, 13));
        let config = Config {
            regions: 1,
            ..CONFIG
        };
        assert_eq!(
            unsafe { regions.allocator(mapping, config, 0, &mut allowance, &mut []) }.err(),
            Some(Error::Capacity)
        );
        assert!(mapping.is_some());
        assert!(
            unsafe { regions.allocator(&mut None, CONFIG, 0, &mut allowance, &mut []) }
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn independent_history_survives_new_generations_and_refunds_after_shut() {
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 10 * PAGE);
    let capacity = initial_capacity(source);
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((capacity, capacity - 10 * PAGE))
    );
    let mut halves = [None, None];
    let original = initial.take().unwrap();
    let original_id = original.id();
    let region = original.region();
    let [_, (credit, _)] = source
        .regions()
        .collect::<Vec<_>>()
        .try_into()
        .ok()
        .unwrap();
    let split = original
        .physical()
        .end()
        .retreat(ByteLength::new(PAGE))
        .unwrap();
    unsafe { source.split(original.retire(), split, &mut halves, Fast) }
        .ok()
        .unwrap();
    let [left, right] = halves.map(Option::unwrap);
    assert_ne!(left.id(), original_id);
    let mut merged = None;
    unsafe { source.merge(left.retire(), right.retire(), &mut merged, Slow) }
        .ok()
        .unwrap();
    let merged = merged.unwrap();
    assert_eq!(merged.physical(), pages(0, 3));
    assert_eq!(allowance.balance().unwrap().occupied().get(), 3 * PAGE);

    let receipt = begin_return(unsafe { merged.retire() });
    let mut cursor = 0;
    loop {
        match source.pending(region, &mut cursor, 1).unwrap() {
            Pending::Found(id) => {
                assert_eq!(id, receipt.id());
                break;
            }
            Pending::More => {}
            Pending::End => panic!("lost return"),
        }
    }
    allowance.shut(Some(credit), Fast).unwrap();
    let done = source.finish_return(receipt.id(), Slow).unwrap();
    assert_eq!(done.physical, pages(0, 3));
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((capacity, capacity))
    );
    allowance.reclaim(Slow).ok().unwrap();
    assert_eq!(source.finish_return(receipt.id(), Fast), Ok(done));
    receipt.acknowledge().unwrap();
    assert_eq!(source.finish_return(receipt.id(), Fast), Err(Error::Stale));
}

#[test]
fn a_split_without_two_return_slots_keeps_the_original_material() {
    let mut initial = None;
    let mut allowance = None;
    provision(
        Config {
            allocations: 3,
            returns: 3,
            ..CONFIG
        },
        3 * PAGE,
        &mut initial,
        &mut allowance,
    );
    let allowance = allowance.unwrap();
    let source = allowance.source();
    let original = unsafe { initial.unwrap().retire() };
    let mut receivers = [None, None];
    unsafe { source.split(original, pages(0, 2).end(), &mut receivers, Fast) }
        .ok()
        .unwrap();
    let [material, returned] = receivers.map(Option::unwrap);
    let receipt = begin_return(unsafe { returned.retire() });
    let result = source.finish_return(receipt.id(), Fast).unwrap();
    let before = allowance.balance().unwrap();
    assert_eq!(before.occupied().get(), 2 * PAGE);

    let original = unsafe { material.retire() };
    let mut receivers = [None, None];
    let (original, failure) =
        unsafe { source.split(original, pages(0, 1).end(), &mut receivers, Fast) }
            .err()
            .unwrap();
    assert_eq!(failure, Error::ReturnCapacity);
    assert_eq!(original.physical(), pages(0, 2));
    assert!(receivers.iter().all(Option::is_none));
    assert_eq!(allowance.balance(), Ok(before));
    assert_eq!(source.finish_return(receipt.id(), Fast), Ok(result));

    receipt.acknowledge().unwrap();
    unsafe { source.split(original, pages(0, 1).end(), &mut receivers, Fast) }
        .ok()
        .unwrap();
    let [left, right] = receivers.map(Option::unwrap);
    assert_eq!(
        [left.physical(), right.physical()],
        [pages(0, 1), pages(1, 2)]
    );
    allowance.shut(Some(left.region()), Fast).unwrap();
    for material in [left, right] {
        let receipt = begin_return(unsafe { material.retire() });
        source.finish_return(receipt.id(), Fast).unwrap();
        receipt.acknowledge().unwrap();
    }
    allowance.reclaim(Fast).ok().unwrap();
}

#[test]
fn split_commit_joins_the_actual_consumer_and_source_turns() {
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 3 * PAGE);
    let original = initial.unwrap();
    let id = original.id();
    let snapshot = original.conversion_input();
    let boundary = pages(0, 1).end();
    let conversion = snapshot.plan_split(boundary).unwrap();
    assert_eq!(conversion.outputs(), [pages(0, 1), pages(1, 3)]);
    let input = TurnLock::new(Some(original));
    let outputs = TurnLock::new([None, None]);
    let before = allowance.balance().unwrap();

    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&input).unwrap();
    plan.insert(&outputs).unwrap();
    plan.acquire(Fast, |held| {
        let original = held
            .access(&input)
            .unwrap()
            .as_ref()
            .unwrap()
            .conversion_input();
        assert!(matches!(
            conversion.preflight(held, [original]),
            Err(Error::Protection)
        ));
    })
    .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    assert_eq!(
        input.acquire(|position| position.as_ref().unwrap().id()),
        Ok(id)
    );
    assert!(
        outputs
            .acquire(|positions| positions.iter().all(Option::is_none))
            .unwrap()
    );

    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    plan.insert(&input).unwrap();
    plan.insert(&outputs).unwrap();
    conversion.plan(&mut plan).unwrap();
    plan.acquire(Slow, |held| {
        let input_snapshot = held
            .access(&input)
            .unwrap()
            .as_ref()
            .unwrap()
            .conversion_input();
        let checked = conversion.preflight(held, [input_snapshot]).unwrap();
        let original = held.access(&input).unwrap().take().unwrap();
        // The original source fixture has never mapped this allocation.
        let converted = unsafe { checked.commit(held, [original.retire()]) };
        *held.access(&outputs).unwrap() = converted.map(Some);
    })
    .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    assert!(matches!(snapshot.plan_split(boundary), Err(Error::Stale)));

    let converted = outputs
        .acquire(|positions| positions.each_mut().map(Option::take))
        .unwrap();
    let receipts = converted.map(|material| {
        let material = material.unwrap();
        assert_ne!(material.id(), id);
        assert_eq!(material.initial_access(), None);
        begin_return(unsafe { material.retire() })
    });
    assert_ne!(receipts[0].id(), receipts[1].id());
    for (receipt, range) in receipts.into_iter().zip(conversion.outputs()) {
        assert_eq!(
            source.finish_return(receipt.id(), Fast).unwrap().physical,
            range
        );
        receipt.acknowledge().unwrap();
    }
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
}

#[test]
fn three_way_conversion_keeps_exact_ranges_and_original_funding() {
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 3 * PAGE);
    let original = initial.unwrap();
    let id = original.id();
    let snapshot = original.conversion_input();
    let cuts = [pages(0, 1).end(), pages(1, 2).end()];
    assert!(matches!(
        snapshot.plan_split_many::<3>(&[cuts[1], cuts[0]]),
        Err(Error::Layout)
    ));
    assert!(matches!(
        snapshot.plan_split_many::<3>(&[cuts[0], cuts[0]]),
        Err(Error::Layout)
    ));
    assert!(matches!(
        snapshot.plan_split_many::<3>(&[cuts[0].retreat(ByteLength::new(1)).unwrap(), cuts[1]]),
        Err(Error::Layout)
    ));
    assert!(matches!(
        snapshot.plan_split_many::<3>(&cuts[..1]),
        Err(Error::Layout)
    ));
    assert!(matches!(
        snapshot.plan_split_many::<{ MAX_CONVERSION_PARTS + 1 }>(&cuts),
        Err(Error::Capacity)
    ));

    let split = snapshot.plan_split_many::<3>(&cuts).unwrap();
    let ranges = [pages(0, 1), pages(1, 2), pages(2, 3)];
    assert_eq!(split.outputs(), ranges);
    let before = allowance.balance().unwrap();
    let precise = TurnLock::new(Some(original));
    let parts = TurnLock::new([const { None }; 3]);
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    plan.insert(&precise).unwrap();
    plan.insert(&parts).unwrap();
    split.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        let input = held
            .access(&precise)
            .unwrap()
            .as_ref()
            .unwrap()
            .conversion_input();
        let checked = split.preflight(held, [input]).unwrap();
        let original = held.access(&precise).unwrap().take().unwrap();
        // No original or output was mapped by this source fixture.
        let outputs = unsafe { checked.commit(held, [original.retire()]) };
        assert_eq!(outputs.each_ref().map(Plot::physical), ranges);
        assert!(outputs.iter().all(|part| part.id() != id));
        *held.access(&parts).unwrap() = outputs.map(Some);
    })
    .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    assert!(matches!(
        snapshot.plan_split_many::<3>(&cuts),
        Err(Error::Stale)
    ));

    let inputs = parts
        .acquire(|parts| {
            parts
                .each_ref()
                .map(|part| part.as_ref().unwrap().conversion_input())
        })
        .unwrap();
    assert!(matches!(
        ConversionInput::plan_merge_many([inputs[1], inputs[0], inputs[2]]),
        Err(Error::Range)
    ));
    assert!(matches!(
        ConversionInput::plan_merge_many([inputs[0], inputs[0], inputs[2]]),
        Err(Error::Range)
    ));
    assert!(matches!(
        ConversionInput::plan_merge_many([inputs[0], inputs[2]]),
        Err(Error::Range)
    ));
    assert!(matches!(
        ConversionInput::plan_merge_many([inputs[0]; MAX_CONVERSION_PARTS + 1]),
        Err(Error::Capacity)
    ));
    let merge = ConversionInput::plan_merge_many(inputs).unwrap();
    assert_eq!(merge.outputs(), [pages(0, 3)]);
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    plan.insert(&precise).unwrap();
    plan.insert(&parts).unwrap();
    merge.plan(&mut plan).unwrap();
    plan.acquire(Slow, |held| {
        let inputs = held
            .access(&parts)
            .unwrap()
            .each_ref()
            .map(|part| part.as_ref().unwrap().conversion_input());
        let checked = merge.preflight(held, inputs).unwrap();
        let originals = held
            .access(&parts)
            .unwrap()
            .each_mut()
            .map(|part| unsafe { part.take().unwrap().retire() });
        let [merged] = unsafe { checked.commit(held, originals) };
        *held.access(&precise).unwrap() = Some(merged);
    })
    .unwrap();
    assert_eq!(allowance.balance(), Ok(before));
    assert!(matches!(
        ConversionInput::plan_merge_many(inputs),
        Err(Error::Stale)
    ));
    let merged = precise.acquire(Option::take).unwrap().unwrap();
    assert_ne!(merged.id(), id);
    assert_eq!(merged.initial_access(), None);
    let receipt = begin_return(unsafe { merged.retire() });
    assert_eq!(receipt.finish(Fast).unwrap().physical, pages(0, 3));
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
    assert_eq!(source.finish_return(receipt.id(), Fast), Err(Error::Stale));
}

#[test]
fn negative_search_checks_both_passes_and_rejects_new_geometry() {
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 3 * PAGE);
    let left = initial.as_ref().unwrap().region();
    let request = Request::new(
        ByteLength::new(2 * PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(0, 4),
        Some(ATTRIBUTES),
        Metadata,
    )
    .unwrap();
    let mut lookup_observations = [LookupObservation::EMPTY; 3];
    let mut lookup = source
        .lookup(request, None, &mut lookup_observations)
        .unwrap();
    loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::NoRange => break,
            Search::Candidate(_) => panic!("occupied or too short"),
        }
    }

    let mut lookup_observations = [LookupObservation::EMPTY; 3];
    let mut lookup = source
        .lookup(request, Some(left), &mut lookup_observations)
        .unwrap();
    // Observe the negative left Region, then make a qualifying range free.
    assert!(matches!(lookup.step(), Ok(Search::Pending)));
    let material = initial.take().unwrap();
    let receipt = begin_return(unsafe { material.retire() });
    receipt.finish(Slow).unwrap();
    loop {
        match lookup.step() {
            Ok(Search::Pending) => {}
            Err(Error::Changed) => break,
            _ => panic!("returned a stale negative"),
        }
    }
    let mut positive_observations = [LookupObservation::EMPTY; 3];
    let mut positive = source
        .lookup(request, None, &mut positive_observations)
        .unwrap();
    let Search::Candidate(candidate) = positive.step().unwrap() else {
        panic!("the stable freed range was not found");
    };
    assert!(candidate.physical().end() <= pages(0, 4).end());
    assert_eq!(candidate.region(), left);

    let later = pages(16, 20);
    let mut adding_observations = [LookupObservation::EMPTY; 3];
    let mut adding = source
        .lookup(
            Request::new(
                ByteLength::new(PAGE),
                Alignment::new(PAGE).unwrap(),
                later,
                None,
                Metadata,
            )
            .unwrap(),
            None,
            &mut adding_observations,
        )
        .unwrap();
    let description = RegionDescription {
        physical: later,
        origin: ATTRIBUTES,
    };
    let budget_before_grant = inspect_budget(source)
        .map(|(total, unassigned)| (total.get(), unassigned.get()))
        .unwrap();
    assert_eq!(
        unsafe { Retirement::new(later).grant(source, description) }.err(),
        Some(Error::Range)
    );
    assert_eq!(
        unsafe { retired(pages(16, 19)).grant(source, description) }.err(),
        Some(Error::Range)
    );
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok(budget_before_grant)
    );
    let mut grant = unsafe { retired(later).grant(source, description) }.unwrap();
    let region = grant.admit(Fast).unwrap();
    assert_eq!(grant.admit(Slow), Ok(region));
    loop {
        match adding.step() {
            Ok(Search::Pending) => {}
            Err(Error::Changed) => break,
            _ => panic!("missed a new published Region"),
        }
    }
    let capacity = initial_capacity(source) + 4 * PAGE;
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((capacity, capacity - 3 * PAGE))
    );
    assert_eq!(allowance.balance().unwrap().occupied().get(), 0);
}

#[test]
fn reservation_and_cancellation_use_the_complete_plan_under_contention() {
    use crate::utils::{allocator::treaty::AllocationConstruction, sync::treaty::TurnWorkspace};
    use std::{sync::mpsc::sync_channel, thread};

    // The Host owner explicitly funds its single actual construction, with a
    // revocable grant limited to its exact allowance, layout and purpose.
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 8 * PAGE);
    let id = allowance.id();
    let (spending, revoker) = metadata_spending(&allowance);
    let construction = Box::leak(Box::new(AllocationConstruction::new()));
    let construction = &*construction;
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(3, 4),
        Some(ATTRIBUTES),
        Metadata,
    )
    .unwrap();
    let mut lookup_observations = [LookupObservation::EMPTY; 3];
    let mut lookup = source
        .lookup(request, None, &mut lookup_observations)
        .unwrap();
    let Search::Candidate(candidate) = lookup.step().unwrap() else {
        panic!("free granule")
    };

    let (hold, held) = sync_channel(0);
    let (release, released) = sync_channel(0);
    thread::scope(|scope| {
        scope.spawn(move || {
            let mut work = TurnWorkspace::<1>::new();
            let mut plan = work.plan();
            construction.plan(&mut plan).unwrap();
            plan.acquire(Fast, |_| {
                hold.send(()).unwrap();
                released.recv().unwrap();
            })
            .unwrap();
        });
        held.recv().unwrap();
        let result = spending.reserve(candidate, construction, Fast);
        release.send(()).unwrap();
        assert_eq!(result, Err(PendError::Acquire(TurnAcquireError::Busy)));
        assert_eq!(allowance.balance().unwrap().reserved().get(), 0);
    });

    assert_eq!(candidate.physical(), pages(3, 4));
    spending.reserve(candidate, construction, Slow).unwrap();
    assert_eq!(allowance.balance().unwrap().reserved().get(), PAGE);

    let mut work = TurnWorkspace::<3>::new();
    let mut plan = work.plan();
    source
        .plan_construction(&mut plan, candidate.region(), id, construction)
        .unwrap();
    plan.acquire(Slow, |locks| construction.shut_held(locks))
        .unwrap()
        .unwrap();
    revoker.revoke().unwrap();
    allowance.shut(Some(candidate.region()), Fast).unwrap();
    construction.cancel(Slow).unwrap();
    assert_eq!(allowance.balance().unwrap().reserved().get(), 0);
    let capacity = initial_capacity(source);
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((capacity, capacity - 3 * PAGE))
    );
}

#[test]
fn initial_allowance_can_shut_and_reclaim_without_the_boot_result() {
    use crate::utils::{allocator::treaty::AllocationConstruction, sync::treaty::TurnWorkspace};
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 3 * PAGE);
    let capacity = initial_capacity(source);
    let original = allowance.id();
    let (original_spending, _) = metadata_spending(&allowance);
    let region = initial.as_ref().unwrap().region();
    let (_, credit) = source.regions().nth(1).unwrap();
    assert_eq!(credit.physical.start(), source.root().end());
    assert_eq!(credit.physical.end(), pages(0, 13).end());
    let other = source.regions().nth(1).unwrap().0;
    let debits = [
        (region, ByteLength::new(PAGE)),
        (other, ByteLength::new(2 * PAGE)),
    ];

    let mut receiver = None;
    let index = source.allowance_candidate().unwrap();
    let mut work = TurnWorkspace::<5>::new();
    let mut plan = work.plan();
    source.plan_allowance(&mut plan, index, &debits).unwrap();
    plan.acquire(Slow, |held| {
        // This fixture is the exclusive source assignment owner and keeps
        // each close responsibility in its exact receiving position.
        unsafe { source.open_allowance(held, index, &debits, &mut receiver) }
    })
    .unwrap()
    .unwrap();
    let second = receiver.take().unwrap();
    assert_eq!(second.balance().unwrap().capacity().get(), 3 * PAGE);
    assert_eq!(source.allowance_candidate(), Err(Error::AllowanceCapacity));
    assert_eq!(
        inspect_budget(source).map(|(total, unassigned)| (total.get(), unassigned.get())),
        Ok((capacity, capacity - 6 * PAGE))
    );

    allowance.shut(None, Slow).unwrap();
    let material = initial.take().unwrap();
    let receipt = begin_return(unsafe { material.retire() });
    source.finish_return(receipt.id(), Fast).unwrap();
    allowance.reclaim(Slow).ok().unwrap();
    let index = source.allowance_candidate().unwrap();
    let mut plan = work.plan();
    source.plan_allowance(&mut plan, index, &debits).unwrap();
    plan.acquire(Fast, |held| unsafe {
        source.open_allowance(held, index, &debits, &mut receiver)
    })
    .unwrap()
    .unwrap();
    let next = receiver.take().unwrap();
    assert_ne!(next.id(), original);

    let construction = &*Box::leak(Box::new(AllocationConstruction::new()));
    let candidate = metadata_candidate(source);
    assert_eq!(
        original_spending.reserve(candidate, construction, Fast),
        Err(PendError::Source(Error::Stale))
    );
    let (spending, _) = metadata_spending(&next);
    spending.reserve(candidate, construction, Fast).unwrap();
    construction.shut().unwrap();
    construction.cancel(Fast).unwrap();

    let mut plan = work.plan();
    source
        .plan_transfer(&mut plan, original, second.id())
        .unwrap();
    assert_eq!(
        plan.acquire(Fast, |held| {
            // A stale role must fail the live Allowance check before either debit.
            unsafe { source.transfer_allowance(held, original, second.id(), ByteLength::new(PAGE)) }
        }),
        Ok(Err(Error::Stale))
    );
    assert_eq!(second.balance().unwrap().capacity().get(), 3 * PAGE);
    assert_eq!(next.balance().unwrap().capacity().get(), 3 * PAGE);
    assert_eq!(
        source.finish_return(receipt.id(), Fast).unwrap().physical,
        pages(0, 3)
    );
}

#[test]
fn lost_return_response_replays_after_active_slot_reuse_and_history_saturation() {
    use crate::utils::allocator::treaty::AllocationConstruction;

    let mut initial = None;
    let mut receiver = None;
    // A single active slot forces the next allocation to reuse it.
    provision(
        Config {
            allocations: 1,
            ..CONFIG
        },
        8 * PAGE,
        &mut initial,
        &mut receiver,
    );
    let allowance = receiver.unwrap();
    let source = allowance.source();
    let (spending, _) = metadata_spending(&allowance);
    let original = initial.take().unwrap();
    let original_id = original.id();
    let region = original.region();
    let mut receipts: [Option<ReturnReceipt>; CONFIG.returns] = [const { None }; CONFIG.returns];
    // The caller loses the response. Recovery discovers the Pending record
    // independently and does not read the original owner's receipt array.
    let _lost = unsafe { original.retire().begin_return(&mut receipts[0]) };
    let Pending::Found(pending) = source.pending(region, &mut 0, CONFIG.returns).unwrap() else {
        panic!("lost response made the return undiscoverable");
    };
    let original_return = source.finish_return(pending, Fast).unwrap();
    assert_eq!(original_return.allocation, original_id);
    let owner_receipt = receipts[0].take().unwrap();
    assert_eq!(owner_receipt.id(), pending);
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(0, 1),
        None,
        Metadata,
    )
    .unwrap();

    for receipt in &mut receipts[1..] {
        let Search::Candidate(candidate) = source
            .lookup(request, None, &mut [LookupObservation::EMPTY; 3])
            .unwrap()
            .step()
            .unwrap()
        else {
            panic!("exact grain was not refunded");
        };
        let construction = &*Box::leak(Box::new(AllocationConstruction::new()));
        let reserved = spending.reserve(candidate, construction, Slow).unwrap();
        assert_eq!(spending.issue(construction, Slow), Ok(reserved));
        let mut issued = None;
        unsafe { construction.take(&mut issued) }.unwrap();
        let issued = issued.unwrap();
        assert_ne!(issued.id(), original_id);
        assert_eq!(issued.physical(), pages(0, 1));
        assert_eq!(
            source
                .finish_return(owner_receipt.id(), Fast)
                .unwrap()
                .allocation,
            original_id
        );
        assert_eq!(allowance.balance().unwrap().occupied().get(), PAGE);
        unsafe { issued.retire().begin_return(receipt) }
            .ok()
            .unwrap();
        receipt.as_ref().unwrap().finish(Slow).unwrap();
    }

    let Search::Candidate(candidate) = source
        .lookup(request, None, &mut [LookupObservation::EMPTY; 3])
        .unwrap()
        .step()
        .unwrap()
    else {
        panic!("metadata saturation cannot rule out a physical range");
    };
    let construction = &*Box::leak(Box::new(AllocationConstruction::new()));
    assert_eq!(
        spending.reserve(candidate, construction, Fast),
        Err(PendError::Source(Error::ReturnCapacity))
    );
    assert_eq!(allowance.balance().unwrap().available().get(), 8 * PAGE);

    owner_receipt.acknowledge().unwrap();
    let reserved = spending.reserve(candidate, construction, Slow).unwrap();
    assert_eq!(spending.issue(construction, Slow), Ok(reserved));
    assert_eq!(
        source.finish_return(owner_receipt.id(), Fast),
        Err(Error::Stale)
    );
    let mut issued = None;
    unsafe { construction.take(&mut issued) }.unwrap();
    let issued = issued.unwrap();
    let old_return = owner_receipt.id();
    let mut occupied_receiver = Some(owner_receipt);
    let (retired, error) = unsafe { issued.retire().begin_return(&mut occupied_receiver) }
        .err()
        .unwrap();
    assert_eq!(error, Error::Receiver);
    assert_eq!(occupied_receiver.as_ref().unwrap().id(), old_return);
    assert_eq!(
        source.pending(region, &mut 0, CONFIG.returns),
        Ok(Pending::End)
    );
    let new_receipt = begin_return(retired);
    source.finish_return(new_receipt.id(), Fast).unwrap();
    assert_eq!(allowance.balance().unwrap().available().get(), 8 * PAGE);
}

#[test]
fn skip_only_advances_the_lookup_with_an_outstanding_candidate() {
    let mut initial = None;
    let (source, _allowance) = source(&mut initial, 3 * PAGE);
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(3, 4),
        None,
        Metadata,
    )
    .unwrap();
    let mut first_observations = [LookupObservation::EMPTY; 3];
    let mut first = source
        .lookup(request, None, &mut first_observations)
        .unwrap();
    let mut second_observations = [LookupObservation::EMPTY; 3];
    let mut second = source
        .lookup(request, None, &mut second_observations)
        .unwrap();
    let Search::Candidate(observed) = first.step().unwrap() else {
        panic!("the first lookup has an eligible grain");
    };
    assert_eq!(second.skip_current(), Err(Error::Stale));
    let Search::Candidate(replayed) = first.step().unwrap() else {
        panic!("the first lookup still holds its candidate");
    };
    assert_eq!(replayed.physical(), observed.physical());
    first.skip_current().unwrap();
    assert_eq!(first.skip_current(), Err(Error::Stale));
    assert!(matches!(first.step(), Ok(Search::Pending)));
    assert!(matches!(first.step(), Err(Error::Busy)));
    let Search::Candidate(independent) = second.step().unwrap() else {
        panic!("the second lookup did not advance");
    };
    assert_eq!(independent.physical(), observed.physical());
}

#[test]
fn source_directory_scale_is_independent_of_joint_lock_capacity() {
    use crate::utils::sync::treaty::{TurnWorkspace, turn_capacity};

    const REGIONS: usize = 6;
    assert!(turn_capacity().is_some_and(|capacity| REGIONS > capacity));
    let mut receiver = None;
    bootstrap(|regions, mapping| {
        let config = Config {
            regions: REGIONS,
            maximum: ByteLength::new(32 * PAGE),
            allocations: 1,
            returns: 1,
            ..CONFIG
        };
        unsafe { regions.allocator(mapping, config, 0, &mut receiver, &mut []) }
            .unwrap()
            .unwrap();
    });
    let allowance = receiver.take().unwrap();
    let source = allowance.source();
    let initial_count = source.regions().count();
    assert_eq!(initial_count, 2);

    for index in initial_count..REGIONS {
        let physical = pages(16 + index as u64, 17 + index as u64);
        let description = RegionDescription {
            physical,
            origin: ATTRIBUTES,
        };
        let mut grant = unsafe { retired(physical).grant(source, description) }.unwrap();
        grant.admit(Fast).unwrap();
    }
    let regions = source.regions().collect::<Vec<_>>();
    assert_eq!(regions.len(), REGIONS);

    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        pages(30, 31),
        None,
        Metadata,
    )
    .unwrap();
    assert!(matches!(
        source.lookup(request, None, &mut [LookupObservation::EMPTY; REGIONS - 1]),
        Err(Error::Capacity)
    ));
    assert!(matches!(
        source.budget(&mut [BudgetObservation::EMPTY; REGIONS - 1]),
        Err(Error::Capacity)
    ));
    let mut lookup_observations = [LookupObservation::EMPTY; REGIONS];
    let mut lookup = source
        .lookup(request, None, &mut lookup_observations)
        .unwrap();
    loop {
        match lookup.step().unwrap() {
            Search::Pending => {}
            Search::NoRange => break,
            Search::Candidate(_) => panic!("unmanaged range was exposed"),
        }
    }

    let from = regions[2].0;
    let to = regions[0].0;
    let move_budget = |from, to, amount| {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        source.plan_budget_transfer(&mut plan, from, to).unwrap();
        plan.acquire(Fast, |held| unsafe {
            source.transfer_budget(held, from, to, amount)
        })
        .unwrap()
        .unwrap();
    };

    // Even moving credit away and back invalidates the first observation.
    let mut observations = [BudgetObservation::EMPTY; REGIONS];
    let mut budget = source.budget(&mut observations).unwrap();
    for _ in 0..REGIONS {
        assert_eq!(budget.step(), Ok(BudgetProgress::Pending));
    }
    move_budget(from, to, ByteLength::new(PAGE));
    move_budget(to, from, ByteLength::new(PAGE));
    loop {
        match budget.step() {
            Ok(BudgetProgress::Pending) => {}
            Err(Error::Changed) => break,
            _ => panic!("a budget ABA survived the second pass"),
        }
    }

    let total = regions.iter().fold(0, |sum, (_, description)| {
        sum + description.physical.length().get()
    });
    for &(id, description) in &regions[1..] {
        move_budget(id, to, description.physical.length());
    }

    // The source still has all its credit; only placement has changed.
    let mut observations = [BudgetObservation::EMPTY; REGIONS];
    let mut budget = source.budget(&mut observations).unwrap();
    loop {
        match budget.step().unwrap() {
            BudgetProgress::Pending => {}
            BudgetProgress::Complete(managed, free) => {
                assert_eq!(managed.get(), total);
                assert_eq!(free, managed);
                break;
            }
        }
    }

    // Assign credit drawn from every Region with just three simultaneous
    // locks, not one for every Region in the source.
    let candidate = source.allowance_candidate().unwrap();
    let debits = [(to, ByteLength::new(total))];
    let mut work = TurnWorkspace::<3>::new();
    let mut plan = work.plan();
    source
        .plan_allowance(&mut plan, candidate, &debits)
        .unwrap();
    plan.acquire(Fast, |held| unsafe {
        source.open_allowance(held, candidate, &debits, &mut receiver)
    })
    .unwrap()
    .unwrap();
    let second = receiver.take().unwrap();
    assert_eq!(second.balance().unwrap().capacity().get(), total);

    let mut observations = [BudgetObservation::EMPTY; REGIONS];
    let mut budget = source.budget(&mut observations).unwrap();
    loop {
        match budget.step().unwrap() {
            BudgetProgress::Pending => {}
            BudgetProgress::Complete(managed, free) => {
                assert_eq!(managed.get(), total);
                assert_eq!(free.get(), 0);
                break;
            }
        }
    }
}

#[test]
fn region_address_index_preserves_identity_and_balances_real_admissions() {
    use crate::utils::allocator::directory::tests::verify;

    // All permutations of four delayed Regions, after two initial Regions.
    // Each fixture has its own exclusive root and disjoint physical scope.
    let mut case = 0u64;
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    if a == b || a == c || a == d || b == c || b == d || c == d {
                        continue;
                    }
                    case += 1;
                    let base = BASE + case * 0x100000;
                    let mut receiver = None;
                    bootstrap_at(base, |regions, mapping| {
                        let config = Config {
                            regions: 6,
                            maximum: ByteLength::new(32 * PAGE),
                            allocations: 1,
                            returns: 1,
                            ..CONFIG
                        };
                        unsafe { regions.allocator(mapping, config, 0, &mut receiver, &mut []) }
                            .unwrap()
                            .unwrap();
                    });
                    let allowance = receiver.take().unwrap();
                    let source = allowance.source();
                    let original = source.regions().collect::<Vec<_>>();
                    assert_eq!(original.len(), 2);
                    for offset in [a, b, c, d] {
                        let physical =
                            range(base + (20 + offset) * PAGE, base + (21 + offset) * PAGE);
                        let description = RegionDescription {
                            physical,
                            origin: ATTRIBUTES,
                        };
                        let mut grant =
                            unsafe { retired(physical).grant(source, description) }.unwrap();
                        let id = grant.admit(Fast).unwrap();
                        assert_eq!(grant.admit(Slow), Ok(id));
                        assert_eq!(source.region(id).unwrap().description().physical, physical);
                        let count = source.regions().count();
                        source
                            .directory
                            .acquire(|directory| verify(directory, &source.regions[..count]))
                            .unwrap();
                    }
                    assert_eq!(source.regions().count(), 6);
                    for (id, description) in original {
                        assert_eq!(source.region(id).unwrap().description(), description);
                    }
                    let existing = source.regions().nth(3).unwrap().1.physical;
                    let count = source.regions().count();
                    source
                        .directory
                        .acquire(|directory| {
                            assert!(matches!(
                                directory.prepare(
                                    &source.regions[..count],
                                    existing,
                                    source.config.maximum
                                ),
                                Err(Error::Overlap)
                            ));
                            let overlapping =
                                range(existing.start().get(), existing.end().get() + PAGE);
                            assert!(matches!(
                                directory.prepare(
                                    &source.regions[..count],
                                    overlapping,
                                    source.config.maximum
                                ),
                                Err(Error::Overlap)
                            ));
                            let outside = range(base + 30 * PAGE, base + 31 * PAGE);
                            assert!(matches!(
                                directory.prepare(
                                    &source.regions[..count],
                                    outside,
                                    ByteLength::new(0)
                                ),
                                Err(Error::Capacity)
                            ));
                            verify(directory, &source.regions[..count]);
                        })
                        .unwrap();
                }
            }
        }
    }
    assert_eq!(case, 24);
}

#[test]
fn maintenance_copy_preflights_both_real_cells_and_settles_their_original_accesses() {
    std::thread::spawn(check_maintenance_copy::<21, false, false>)
        .join()
        .unwrap();
}

#[test]
fn maintenance_copy_preserves_both_quiescent_cells_when_nodes_are_insufficient() {
    std::thread::spawn(check_maintenance_copy::<20, false, false>)
        .join()
        .unwrap();
}

// The four disjoint trees each retain their original Edge Pool, Node chain,
// Origin and independent holding position.
const COPY_DEEP_TURNS: usize = 5 + 4 * HOLDING_TURNS;

#[test]
fn maintenance_copy_counts_both_disjoint_maximum_holding_paths_and_byte_grants() {
    std::thread::spawn(check_maintenance_copy::<COPY_DEEP_TURNS, true, false>)
        .join()
        .unwrap();
    std::thread::spawn(check_maintenance_copy::<{ COPY_DEEP_TURNS - 1 }, true, false>)
        .join()
        .unwrap();
}

#[test]
fn maintenance_copy_rejects_one_shared_edge_slot_without_adopting_either_side() {
    std::thread::spawn(check_maintenance_copy::<20, false, true>)
        .join()
        .unwrap();
}

fn check_maintenance_copy<const N: usize, const DEEP: bool, const SHARED: bool>() {
    use crate::basis::{
        cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        care::CareSlice,
        care::{CareCopy, CareOutcome, CareReceiver},
        hold,
        material::{
            CarePhase, CellObject, CellPermit, CellReturn, CellStorage, Error as CellError, Rights,
            derive_access, grip,
        },
    };
    use crate::utils::allocator::treaty::{AllocationConstruction, MappedStorage, RamPurpose};
    use {
        limen_treaty::model::PageOffset,
        metal::model::{ByteOffset, ByteRange, PageCount, PageSize},
    };
    crate::utils::sync::local::supply::<N>();
    assert_eq!(crate::utils::sync::treaty::turn_capacity(), Some(N));
    let mut original = None;
    let (source, allowance) = source(&mut original, 8 * PAGE);
    let balance = allowance.balance().unwrap();

    let publish = || {
        let space = Box::leak(Box::new(InitialSpend::for_cells()));
        let mut spending = None;
        let mut closing = None;
        unsafe {
            space.publish_initial(
                &allowance,
                ByteLength::new(PAGE),
                Alignment::new(PAGE).unwrap(),
                InitialPend {
                    spending: &mut spending,
                    closing: &mut closing,
                },
                Fast,
            )
        }
        .unwrap();
        let spending = spending.unwrap();
        let request = Request::new(
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            pages(6, 13),
            Some(ATTRIBUTES),
            RamPurpose::Cell,
        )
        .unwrap();
        let mut observations = [LookupObservation::EMPTY; 3];
        let mut lookup = source.lookup(request, None, &mut observations).unwrap();
        let candidate = loop {
            match lookup.step().unwrap() {
                Search::Pending => {}
                Search::Candidate(candidate) => break candidate,
                Search::NoRange => panic!("actual ordinary Cell"),
            }
        };
        let position = Box::leak(Box::new(AllocationConstruction::new()));
        let id = spending.reserve(candidate, position, Fast).unwrap();
        assert_eq!(spending.issue(position, Fast), Ok(id));
        let mut material = None;
        unsafe { position.take(&mut material) }.unwrap();
        let material = material.unwrap();
        let physical = material.physical();
        let mapped = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
        let mapping =
            unsafe { MappedRange::new(physical, &mut mapped.0[..PAGE as usize]) }.unwrap();
        let material = unsafe { MappedStorage::prepare(material, mapping) }
            .ok()
            .unwrap();
        let slot = Box::leak(Box::new(
            CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
        ));
        let private = slot.create_private(spending, material, Fast).ok().unwrap();
        let cell = private.id();
        closing.unwrap().revoke().unwrap();
        spending.release().unwrap();
        let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let position: &'static ObjectSlot<CellObject> = Box::leak(Box::new(ObjectSlot::new()));
        let returning: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
        let object = private
            .publish_in(home.directory(), position, returning, Fast)
            .ok()
            .unwrap();
        (home, position, returning, object, cell, id, physical)
    };
    let (
        source_home,
        source_position,
        source_return,
        source_object,
        source_cell,
        source_allocation,
        source_physical,
    ) = publish();
    let (
        target_home,
        target_position,
        target_return,
        target_object,
        target_cell,
        target_allocation,
        target_physical,
    ) = publish();
    assert!(!source_physical.overlaps(target_physical));
    let granule = PageSize::new(PAGE).unwrap();
    let (source_flat, source_issuer, source_delete, source_grants) =
        FundedFlat::publish::<12>(flat_slot::<1>(), PageCount::new(1), granule);
    let (target_flat, target_issuer, target_delete, target_grants) =
        FundedFlat::publish::<12>(flat_slot::<1>(), PageCount::new(1), granule);
    let window = PageRange::new(PageOffset::new(0), PageOffset::new(1)).unwrap();
    let (source_hold, _) =
        source_grants.grant(&source_flat, &source_issuer, window, FlatRight::Hold);
    let (target_hold, _) =
        target_grants.grant(&target_flat, &target_issuer, window, FlatRight::Hold);
    let from = place_shared_cell(
        &source_flat,
        PageOffset::new(0),
        &source_object,
        source_cell,
        source_hold,
    )
    .unwrap();
    let to = place_shared_cell(
        &target_flat,
        PageOffset::new(0),
        &target_object,
        target_cell,
        target_hold,
    )
    .unwrap();
    let (source_control, revoke_source_control) =
        source_grants.grant(&source_flat, &source_issuer, window, FlatRight::Maintain);
    let (target_control, _) =
        target_grants.grant(&target_flat, &target_issuer, window, FlatRight::Maintain);
    let deepen = |funding: &FundedFlat, flat: &Flat, issuer: &FlatIssuer, mut control| {
        if DEEP {
            for _ in 1..MAX_DEPTH {
                control = funding.derive(flat, issuer, control).0;
            }
            control = funding.move_grant(control);
        }
        control
    };
    let source_control = deepen(&source_grants, &source_flat, &source_issuer, source_control);
    let target_control = deepen(&target_grants, &target_flat, &target_issuer, target_control);
    let (source_reserve, _) =
        source_grants.grant(&source_flat, &source_issuer, window, FlatRight::Maintain);
    let (target_reserve, _) =
        target_grants.grant(&target_flat, &target_issuer, window, FlatRight::Maintain);
    let (source_release, _) =
        source_grants.grant(&source_flat, &source_issuer, window, FlatRight::Release);
    let (target_release, _) =
        target_grants.grant(&target_flat, &target_issuer, window, FlatRight::Release);
    let (source_ticket, read_round) = begin_flat_maintenance(
        &source_flat,
        from,
        CareMode::ReadOnly,
        source_control,
        source_reserve,
        Box::leak(Box::new(CareRequest::new())),
    );
    let (target_ticket, write_round) = begin_flat_maintenance(
        &target_flat,
        to,
        CareMode::ReadWrite,
        target_control,
        target_reserve,
        Box::leak(Box::new(CareRequest::new())),
    );
    for (flat, held, round) in [
        (&source_flat, from, read_round),
        (&target_flat, to, write_round),
    ] {
        assert_eq!(
            unsafe { flat.advance_maintenance(held, round, Fast) },
            Ok(CarePhase::Synchronizing { after: None })
        );
        assert_eq!(
            unsafe { flat.advance_maintenance(held, round, Fast) },
            Ok(CarePhase::Quiescent { after: None })
        );
    }
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(16)).unwrap();
    let copy: &'static CareCopy = Box::leak(Box::new(CareCopy::new()));
    // The roots and branches remain independent even if their edges have
    // one shared supply. The deepest case uses independent supplies.
    let source_funding = super::fund_pend_pool::<CellPermit>();
    let target_funding = (!SHARED).then(super::fund_pend_pool::<CellPermit>);
    let deepen_physical =
        |object: &crate::basis::cage::Published<CellObject>,
         request,
         funding: &super::pool::FundedPendPool<CellPermit>| {
            let root = Box::leak(Box::new(HoldingSlot::new()));
            let (mut grant, revoker) = object
                .issue_access(RootSupply::new(funding.supply, root), range, request, Fast)
                .unwrap();
            let mut path = Vec::new();
            path.push((funding.root(object, grant.pend_id()), grant));
            if DEEP {
                for _ in 1..MAX_DEPTH {
                    let position = Box::leak(Box::new(HoldingSlot::new()));
                    grant = derive_access(grant, funding.supply, position, range, request, Fast)
                        .unwrap()
                        .0;
                    path.push((funding.child(grant.pend_id()), grant));
                }
                let receiver = Box::leak(Box::new(HoldingSlot::<CellPermit>::new()));
                let mut work = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
                let mut pins = [const { None }; HOLDING_PINS];
                let mut plan = work.plan_with_pins(&mut pins);
                grant.plan(&mut plan).unwrap();
                receiver.plan(&mut plan);
                grant = plan
                    .acquire(Fast, |held| {
                        grant.deliver(held, receiver, DeliveryMode::Transfer)
                    })
                    .unwrap()
                    .unwrap();
                path.last_mut().unwrap().1 = grant;
            }
            (grant, revoker, path)
        };
    let (source_authority, _, source_path) = deepen_physical(
        &source_object,
        copy.access_request(read_round, Rights::READ),
        &source_funding,
    );
    let (target_authority, revoke_target, target_path) = deepen_physical(
        &target_object,
        copy.access_request(write_round, Rights::WRITE),
        target_funding.as_ref().unwrap_or(&source_funding),
    );
    let mut read = CareSlice {
        held: from,
        round: read_round,
        after: None,
        authority: source_authority,
        control: source_control,
        range,
    };
    let mut write = CareSlice {
        held: to,
        round: write_round,
        after: None,
        authority: target_authority,
        control: target_control,
        range,
    };
    // Wrong second-side grant rejects both preparations, including the
    // valid first-side preflight and the read-only source.
    let wrong = CareSlice {
        authority: source_authority,
        ..write
    };
    assert_eq!(
        copy.prepare(&source_flat, read, &target_flat, wrong, Fast),
        Err(hold::Error::Cell(CellError::Scope))
    );
    assert_eq!(
        source_flat.maintenance_phase(from, read_round, Fast),
        Ok(CarePhase::Quiescent { after: None })
    );
    assert_eq!(
        target_flat.maintenance_phase(to, write_round, Fast),
        Ok(CarePhase::Quiescent { after: None })
    );
    assert_eq!(copy.observe(), Ok(None));
    let mut history = None;
    // Two Flat slots, two Cell slots and the Copy receiver: five.
    // Each shallow pooled path costs four Turns (holding, record, Origin
    // and Edge Pool), with no overlap across the four original trees.
    let required = if DEEP {
        COPY_DEEP_TURNS
    } else if SHARED {
        // Both the record Pool and the Edge Pool are shared. Only the
        // protected Edge Pool is a deduplicated Turn, not the two records.
        20
    } else {
        21
    };
    if N < required {
        assert_eq!(
            copy.prepare(&source_flat, read, &target_flat, write, Fast),
            Err(hold::Error::Acquire(TurnAcquireError::Capacity))
        );
        assert_eq!(copy.observe(), Ok(None));
        assert_eq!(
            source_flat.maintenance_phase(from, read_round, Fast),
            Ok(CarePhase::Quiescent { after: None })
        );
        assert_eq!(
            target_flat.maintenance_phase(to, write_round, Fast),
            Ok(CarePhase::Quiescent { after: None })
        );
    } else {
        let ids = copy
            .prepare(&source_flat, read, &target_flat, write, Fast)
            .unwrap();
        let other: &'static CareCopy = Box::leak(Box::new(CareCopy::new()));
        let check = || {
            source_flat.check_copy_participant(from, read_round, ids[0], copy, other);
            target_flat.check_copy_participant(to, write_round, ids[1], copy, other);
            assert_eq!(other.observe(), Ok(None));
        };
        check();
        assert_eq!(
            copy.cancel(&target_flat, &source_flat, ids, Fast),
            Err(hold::Error::Scope)
        );
        assert_eq!(copy.observe(), Ok(Some(ids)));
        assert_eq!(
            copy.accept(
                &source_flat,
                &target_flat,
                ids,
                [source_reserve, target_control],
                Fast
            ),
            Err(hold::Error::Scope)
        );
        let mut reserved = Vec::new();
        let pool = source_funding.edges;
        let original = pool.capacity().unwrap().free;
        if SHARED {
            assert!(original >= 2);
            for _ in 1..original {
                let mut position = None;
                pool.reserve(&mut position).unwrap();
                reserved.push(position.unwrap());
            }
            assert_eq!(pool.capacity().unwrap().free, 1);
            assert_eq!(
                copy.accept(
                    &source_flat,
                    &target_flat,
                    ids,
                    [source_control, target_control],
                    Fast
                ),
                Err(hold::Error::Cell(CellError::Pend(PendError::Pool(
                    crate::utils::allocator::treaty::pool::Error::Full
                ))))
            );
            assert_eq!(pool.capacity().unwrap().free, 1);
            assert_eq!(copy.observe(), Ok(Some(ids)));
            assert_eq!(unsafe { copy.copy(ids) }, Err(hold::Error::Conflict));
            reserved
                .pop()
                .unwrap()
                .cancel()
                .map_err(|(_, error)| error)
                .unwrap();
            assert_eq!(pool.capacity().unwrap().free, 2);
        }
        copy.accept(
            &source_flat,
            &target_flat,
            ids,
            [source_control, target_control],
            Fast,
        )
        .unwrap();
        check();
        if SHARED {
            assert_eq!(pool.capacity().unwrap().free, 0);
            for position in reserved {
                position.cancel().map_err(|(_, error)| error).unwrap();
            }
            assert_eq!(pool.capacity().unwrap().free, original - 2);
        }
        revoke_source_control.revoke().unwrap();
        assert_eq!(
            copy.finish(&source_flat, &target_flat, ids, Fast),
            Err(hold::Error::Conflict)
        );
        let CareReceiver::Copy(resident) = target_flat
            .maintenance_receiver(to, write_round, ids[1], Fast)
            .unwrap()
        else {
            panic!("original two-sided copy receiver");
        };
        assert!(core::ptr::eq(resident, copy));
        assert_eq!(resident.original_pair(ids[1]), Ok(ids));
        let recovery = CareReceiver::Copy(resident);
        assert_eq!(
            recovery.recover(ids[1], Fast),
            Err(hold::Error::Acquire(TurnAcquireError::Busy))
        );
        if DEEP {
            crate::basis::care::while_copy_executing(resident, ids, || {
                assert_eq!(
                    recovery.recover(ids[1], Fast),
                    Err(hold::Error::Acquire(TurnAcquireError::Busy))
                );
                assert_eq!(
                    unsafe { resident.copy(ids) },
                    Err(hold::Error::Acquire(TurnAcquireError::Busy))
                );
                assert_eq!(
                    resident.finish(&source_flat, &target_flat, ids, Fast),
                    Err(hold::Error::Conflict)
                );
                assert_eq!(
                    target_flat.open_maintained(
                        to,
                        write_round,
                        None,
                        target_ticket,
                        target_control,
                        Fast
                    ),
                    Err(hold::Error::Conflict)
                );
            });
            // The claim completed the byte effect, but neither original
            // Cell has received its material until the joint settlement.
            assert_eq!(resident.receipt(ids), Ok(None));
            for (flat, at, round, access) in [
                (&source_flat, from, read_round, ids[0]),
                (&target_flat, to, write_round, ids[1]),
            ] {
                assert_eq!(
                    flat.maintenance_phase(at, round, Fast),
                    Ok(CarePhase::Accessing { access })
                );
            }
            assert_eq!(recovery.recover(ids[1], Fast), Ok(CareOutcome::Completed));
        } else {
            assert_eq!(
                unsafe { recovery.advance(ids[1], Fast) },
                Ok(CareOutcome::Completed)
            );
        }
        assert_eq!(copy.receipt(ids), Ok(Some(CareOutcome::Completed)));
        assert_eq!(
            copy.finish(&target_flat, &source_flat, ids, Fast),
            Err(hold::Error::Scope)
        );
        copy.finish(&source_flat, &target_flat, ids, Fast).unwrap();
        assert_eq!(copy.acknowledge([ids[1], ids[0]]), Err(hold::Error::Scope));
        copy.acknowledge(ids).unwrap();
        source_flat
            .takeover_maintenance(from, read_round, source_ticket, source_reserve, Fast)
            .unwrap();
        read.control = source_reserve;
        read.after = Some(ids[0]);
        write.after = Some(ids[1]);
        for (flat, slice) in [(&source_flat, read), (&target_flat, write)] {
            assert_eq!(
                unsafe { flat.advance_maintenance(slice.held, slice.round, Fast) },
                Ok(CarePhase::Quiescent { after: slice.after })
            );
        }

        // Both previous boundaries have been consumed. A missing source
        // or the source's id at the destination must not issue either side.
        for (source_after, target_after) in [(None, write.after), (read.after, read.after)] {
            assert_eq!(
                copy.prepare(
                    &source_flat,
                    CareSlice {
                        after: source_after,
                        ..read
                    },
                    &target_flat,
                    CareSlice {
                        after: target_after,
                        ..write
                    },
                    Fast
                ),
                Err(hold::Error::Cell(CellError::Access))
            );
            assert_eq!(copy.observe(), Ok(None));
            for (flat, slice) in [(&source_flat, read), (&target_flat, write)] {
                assert_eq!(
                    flat.maintenance_phase(slice.held, slice.round, Fast),
                    Ok(CarePhase::Quiescent { after: slice.after })
                );
            }
        }

        // Revocation of the second grant after Prepare must leave both
        // original work positions Prepared; cancellation remains valid.
        let next = copy
            .prepare(&source_flat, read, &target_flat, write, Fast)
            .unwrap();
        // Reusing the receiver cannot make the previous pair authoritative
        // over the new preparation, even under the same maintenance rounds.
        assert_ne!(next, ids);
        // The pair, including both generations, belongs to a single
        // preparation. Neither valid side can admit a mixed attempt.
        for mixed in [[next[0], ids[1]], [ids[0], next[1]]] {
            assert_eq!(
                copy.accept(
                    &source_flat,
                    &target_flat,
                    mixed,
                    [read.control, target_control],
                    Fast
                ),
                Err(hold::Error::Scope)
            );
            assert_eq!(copy.observe(), Ok(Some(next)));
        }
        assert_eq!(unsafe { copy.copy(ids) }, Err(hold::Error::Scope));
        assert_eq!(
            copy.finish(&source_flat, &target_flat, ids, Fast),
            Err(hold::Error::Scope)
        );
        assert_eq!(
            copy.cancel(&source_flat, &target_flat, ids, Fast),
            Err(hold::Error::Scope)
        );
        revoke_target.revoke().unwrap();
        assert_eq!(
            copy.accept(
                &source_flat,
                &target_flat,
                next,
                [read.control, target_control],
                Fast
            ),
            Err(hold::Error::Cell(CellError::Pend(PendError::Revoked)))
        );
        assert_eq!(copy.observe(), Ok(Some(next)));
        assert_eq!(unsafe { copy.copy(next) }, Err(hold::Error::Conflict));
        for (flat, slice, access) in [
            (&source_flat, read, next[0]),
            (&target_flat, write, next[1]),
        ] {
            assert_eq!(
                flat.maintenance_phase(slice.held, slice.round, Fast),
                Ok(CarePhase::Accessing { access })
            );
        }
        copy.cancel(&source_flat, &target_flat, next, Fast).unwrap();
        assert_eq!(copy.observe(), Ok(None));
        assert_eq!(copy.receipt(next), Ok(Some(CareOutcome::Cancelled)));
        assert_eq!(copy.original_pair(next[1]), Ok(next));
        assert_eq!(
            copy.finish(&source_flat, &target_flat, next, Fast),
            Err(hold::Error::Conflict)
        );
        for (flat, slice, access) in [
            (&source_flat, read, next[0]),
            (&target_flat, write, next[1]),
        ] {
            assert_eq!(
                flat.maintenance_phase(slice.held, slice.round, Fast),
                Ok(CarePhase::Synchronizing {
                    after: Some(access)
                })
            );
        }
        history = Some(next);
        read.after = Some(next[0]);
        write.after = Some(next[1]);
        assert_eq!(
            unsafe { target_flat.advance_maintenance(to, write_round, Fast) },
            Ok(CarePhase::Quiescent { after: write.after })
        );
        // The new quiet boundary supersedes the prior completed operation.
        // Rejecting its stale exit must preserve the active request and gate.
        assert_eq!(
            target_flat.open_maintained(
                to,
                write_round,
                Some(ids[1]),
                target_ticket,
                target_control,
                Fast,
            ),
            Err(hold::Error::Cell(CellError::Access))
        );
        assert_eq!(
            target_flat.maintenance_phase(to, write_round, Fast),
            Ok(CarePhase::Quiescent { after: write.after })
        );
    }

    for (
        flat,
        slice,
        ticket,
        release,
        home,
        position,
        returning,
        object,
        path,
        cell,
        allocation,
        physical,
    ) in [
        (
            &source_flat,
            read,
            source_ticket,
            source_release,
            source_home,
            source_position,
            source_return,
            source_object,
            source_path,
            source_cell,
            source_allocation,
            source_physical,
        ),
        (
            &target_flat,
            write,
            target_ticket,
            target_release,
            target_home,
            target_position,
            target_return,
            target_object,
            target_path,
            target_cell,
            target_allocation,
            target_physical,
        ),
    ] {
        assert_eq!(
            unsafe { flat.advance_maintenance(slice.held, slice.round, Fast) },
            Ok(CarePhase::Quiescent { after: slice.after })
        );
        flat.release_maintained(
            slice.held,
            slice.round,
            slice.after,
            ticket,
            slice.control,
            release,
            returning,
            Fast,
        )
        .unwrap();
        assert_eq!(returning.observe(), Ok(Some(cell)));
        for (record, grant) in path.into_iter().rev() {
            grant.release().unwrap();
            record.reclaim(Fast).unwrap();
        }
        object.revoke(Fast).unwrap();
        assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = position.returned().unwrap().unwrap();
        let custody = returned.take().unwrap();
        assert_eq!(custody.id(), cell);
        assert!(core::ptr::eq(custody.placed_return().unwrap(), returning));
        returned.retire(Fast).unwrap();
        home.begin_close().unwrap();
        assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
        let mut retired = None;
        unsafe { returning.retire(cell, &mut retired, Fast) }.unwrap();
        let receipt = begin_return(retired.take().unwrap());
        let returned = receipt.finish(Fast).unwrap();
        assert_eq!(returned.allocation, allocation);
        assert_eq!(returned.physical, physical);
        receipt.acknowledge().unwrap();
    }
    if let Some(funding) = target_funding {
        funding.finish();
    }
    source_funding.finish();
    if let Some(ids) = history {
        assert_eq!(source_flat.inspect(from.start), Ok(None));
        assert_eq!(target_flat.inspect(to.start), Ok(None));
        copy.cancel(&source_flat, &target_flat, ids, Fast).unwrap();
        assert_eq!(
            CareReceiver::Copy(copy).recover(ids[1], Fast),
            Ok(CareOutcome::Cancelled)
        );
        copy.acknowledge(ids).unwrap();
        assert_eq!(
            CareReceiver::Copy(copy).recover(ids[1], Fast),
            Err(hold::Error::Gone)
        );
    }
    for (flat, delete, funding) in [
        (&source_flat, source_delete, source_grants),
        (&target_flat, target_delete, target_grants),
    ] {
        flat.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(delete, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        funding.finish();
    }
    assert_eq!(allowance.balance(), Ok(balance));
}

#[test]
fn spending_window_is_rechecked_before_the_original_charge() {
    use crate::utils::allocator::treaty::AllocationConstruction;
    let mut initial = None;
    let (source, allowance) = source(&mut initial, 8 * PAGE);
    let candidate = metadata_candidate(source);
    let space = Box::leak(Box::new(InitialSpend::new().within(pages(4, 5))));
    let (mut spending, mut closing) = (None, None);
    unsafe {
        space.publish_initial(
            &allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            InitialPend {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let before = allowance.balance().unwrap();
    let position = Box::leak(Box::new(AllocationConstruction::new()));
    assert_eq!(
        spending.unwrap().reserve(candidate, position, Fast),
        Err(PendError::Source(Error::PermitLimit))
    );
    assert_eq!(allowance.balance(), Ok(before));
    closing.unwrap().revoke().unwrap();
    spending.unwrap().release().unwrap();
}

#[test]
fn temporary_cell_borrow_ends_before_release_and_exact_reissue() {
    use crate::basis::material::{CellReturn, CellStorage, grip};
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    let slot = Box::leak(Box::new(
        CellStorage::for_general(Box::leak(Box::new(grip::Pool::<1>::new()))).unwrap(),
    ));
    let exit = Box::leak(Box::new(CellReturn::new()));
    let mut previous = None;
    for _ in 0..2 {
        let (material, handle, revoker) = one_cell_page(&allowance);
        let allocation = material.id();
        let physical = material.physical();
        let (material, _) = slot
            .prepare_private(handle, material, Some(b"denied"), Fast)
            .err()
            .unwrap();
        // This fixture initialized the entire private page to 0x7b.
        let (plot, mut mapping) = material.into_parts();
        assert!(
            mapping
                .bytes()
                .iter()
                .all(|byte| unsafe { byte.assume_init() } == 0x7b)
        );
        let material =
            unsafe { crate::utils::allocator::treaty::MappedStorage::prepare(plot, mapping) }
                .ok()
                .unwrap();
        let prepared = slot
            .prepare_private(handle, material, None, Fast)
            .ok()
            .unwrap();
        let id = prepared.id();
        revoker.revoke().unwrap();
        handle.release().unwrap();
        // Exclusive fixture memory has no hardware or other CPU users.
        let private = unsafe { prepared.confirm_closed() };
        private.release(exit, Fast).ok().unwrap();
        let mut retired = None;
        if let Some((old, old_allocation, old_physical)) = previous {
            assert_eq!(physical, old_physical);
            assert_ne!(id, old);
            assert_ne!(allocation, old_allocation);
            assert!(unsafe { exit.retire(old, &mut retired, Fast) }.is_err());
            assert!(retired.is_none());
        }
        unsafe { exit.retire(id, &mut retired, Fast) }.unwrap();
        let receipt = begin_return(retired.unwrap());
        receipt.finish(Fast).unwrap();
        receipt.acknowledge().unwrap();
        assert_eq!(allowance.balance(), Ok(before));
        previous = Some((id, allocation, physical));
    }
}

#[test]
fn boot_metadata_retries_the_original_charge_and_refunds_both_groups() {
    use crate::entry::boot::metadata::PendStorage;

    unsafe fn map(physical: PhysicalRange) -> MappedRange<'static> {
        let bytes = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
        unsafe { MappedRange::new(physical, &mut bytes.0[..PAGE as usize]) }.unwrap()
    }

    let allowance = cell_allowance();
    let other = cell_allowance();
    let before = allowance.balance().unwrap();
    let alignment = Alignment::new(PAGE).unwrap();
    let pair = || Box::leak(Box::new(PendStorage::<usize>::new()));
    assert!(matches!(
        pair().prepare(pages(6, 7), pages(6, 7), alignment),
        Err(PendError::Source(Error::Overlap))
    ));
    let mut groups = pair().prepare(pages(6, 7), pages(7, 8), alignment).unwrap();
    let mut scratch = [LookupObservation::EMPTY; 3];
    assert!(unsafe { groups.install(&allowance, map, &mut []) }.is_err());
    assert!(matches!(
        unsafe { groups.install(&other, map, &mut scratch) },
        Err(PendError::Source(Error::PermitOrigin))
    ));
    let (_, edges) = unsafe { groups.install(&allowance, map, &mut scratch) }.unwrap();
    assert!(edges.capacity().unwrap().free > 0);
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        before.occupied().get() + 2 * PAGE
    );
    assert!(matches!(
        unsafe { groups.install(&allowance, map, &mut scratch) },
        Err(PendError::Installed)
    ));
    unsafe { groups.finish() }.unwrap();
    unsafe { groups.finish() }.unwrap();
    assert_eq!(allowance.balance(), Ok(before));

    // One genuine spare page. Reject the second group without leaking the first.
    let (_, short) = source(&mut None, 4 * PAGE);
    let before = short.balance().unwrap();
    let mut groups = pair().prepare(pages(6, 7), pages(7, 8), alignment).unwrap();
    assert!(unsafe { groups.install(&short, map, &mut scratch) }.is_err());
    assert_eq!(
        short.balance().unwrap().occupied().get(),
        before.occupied().get() + PAGE
    );
    unsafe { groups.finish() }.unwrap();
    assert_eq!(short.balance(), Ok(before));
}

#[test]
fn boot_metadata_failed_mapping_refunds_issued_material_without_installation() {
    use crate::entry::boot::metadata::Storage;
    unsafe fn wrong_range(_: PhysicalRange) -> MappedRange<'static> {
        let bytes = Box::leak(Box::new(Mapped([MaybeUninit::uninit(); 2 * PAGE as usize])));
        unsafe { MappedRange::new(pages(10, 11), &mut bytes.0[..PAGE as usize]) }.unwrap()
    }
    let allowance = cell_allowance();
    let before = allowance.balance().unwrap();
    for _ in 0..2 {
        let storage = Box::leak(Box::new(Storage::<usize>::new()));
        let mut group = storage
            .prepare(pages(6, 7), Alignment::new(PAGE).unwrap())
            .unwrap();
        for _ in 0..2 {
            assert!(matches!(
                unsafe {
                    group.install(&allowance, wrong_range, &mut [LookupObservation::EMPTY; 3])
                },
                Err(PendError::Source(Error::Range))
            ));
            assert_eq!(
                allowance.balance().unwrap().occupied().get(),
                before.occupied().get() + PAGE
            );
        }
        unsafe { group.finish() }.unwrap();
        unsafe { group.finish() }.unwrap();
        assert_eq!(allowance.balance().unwrap(), before);
    }
}
