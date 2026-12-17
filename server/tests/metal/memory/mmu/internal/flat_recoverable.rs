//! Recoverable contents restored, accessed, preserved and returned by the native owner.
#[path = "../../../../basis/flat/native_destination.rs"]
mod flat_home;
use limen_server::cross::custody::internal::Custody;

use core::{mem::MaybeUninit, num::NonZeroU64};
use {
    limen_server::{
        basis::{
            cage::{
                CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published,
                consent::{ReceiveId, Receiver},
            },
            cell::{
                self, CareId, CareMode, CarePhase, CellId, CellObject, CellPermit, CellReturn,
                CellStorage, Rights, UseDiscovery, UseId, UseReceiver, UseStorage,
            },
            flat::{
                self, CareControl, CareCopy, CareOutcome, CareReceipt, CareRequest, CareRequestId,
                CareRequestState, CareResult, CareSlice, ContentConfirmation, ContentEvidenceIssue,
                ContentEvidencePermit, ContentEvidenceReceiver, ContentStorage, Flat, FlatId,
                FlatPermit, FlatRetirement, FlatRight, FlatStorage, HeldAt, Phase, Publication,
                RECOVERY_ROLE_COUNT, RecoveryHolding, RecoveryIssue, RecoveryReceiver,
                SlotOperation, SlotRequest, SlotResult, SlotStorage,
                data::{Action, Boundary, DecisionId, DecisionState, Evidence, Spec},
            },
            nest::{NestReserve, SpanId, ViewId, ViewProgress, delivery},
            pend::{
                self, HoldingAccess, HoldingSlot, PendPool, RootSupply,
                initial::{Handle, Initial, InitialSpend, Revoker},
            },
        },
        utils::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, LookupObservation, MappedStorage,
                RamPurpose, Request, Search,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::{boot::treaty::write, memory::access::treaty::ram::MappedRange},
};
use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{
        Alignment, ByteLength, ByteOffset, ByteRange, InternalAddress, PageCount, PageSize,
        PhysicalRange,
    },
};

use super::{cell_authority, flat_authority, range, reserve_authority, retire_flat};
#[path = "issue_supply.rs"]
mod issue_supply;
#[cfg(target_arch = "riscv64")]
#[path = "ram_pager.rs"]
pub(crate) mod ram_pager;
#[path = "recovery_fill.rs"]
mod recovery_fill;
#[path = "recovery_publish.rs"]
mod recovery_publish;
#[path = "recovery_source.rs"]
mod recovery_source;
#[path = "shared_recovery.rs"]
mod shared_recovery;

const PAGE: u64 = 4096;
const ROLES: usize = RECOVERY_ROLE_COUNT - 1;
const INITIAL_WORD: u64 = 0x37ce_1723_5bee_a169;
const UPDATED_WORD: u64 = 0x71e4_383c_d79c_635a;
const FAR_WORD: u64 = 0xfaf3_6a10_86e2_09d5;

fn tail_word(after_eviction: bool) -> u64 {
    #[cfg(target_arch = "riscv64")]
    if after_eviction {
        return ram_pager::CLIENT_TAIL;
    }
    #[cfg(not(target_arch = "riscv64"))]
    let _ = after_eviction;
    FAR_WORD
}

static RECOVERY_ISSUE: RecoveryIssue = RecoveryIssue::new();
static RECOVERY_ROLES: [RecoveryReceiver; ROLES] = [const { RecoveryReceiver::new() }; ROLES];
static DELETE_TARGET: RecoveryReceiver = RecoveryReceiver::new();
static mut RECOVERY_RETURN: MaybeUninit<FlatRetirement> = MaybeUninit::uninit();
static STAGE_RETURN: FlatRetirement = FlatRetirement::new();
static mut SLOTS: [SlotStorage<1>; 2] = [const { SlotStorage::new() }; 2];
static mut FLATS: [MaybeUninit<FlatStorage>; 2] = [const { MaybeUninit::uninit() }; 2];
static mut CONTENT: ContentStorage<2> = ContentStorage::new();
static mut ACCESSES: [UseStorage<3>; 2] = [const { UseStorage::new() }; 2];
static mut CELLS: [MaybeUninit<CellStorage>; 2] = [const { MaybeUninit::uninit() }; 2];
static STAGE_SPENDING: InitialSpend = InitialSpend::for_cells();
static STAGE_ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static STAGE_HOME: CageStorage = CageStorage::new();
static STAGE_CELL: ObjectSlot<CellObject> = ObjectSlot::new();
static STAGE_CELL_RETURN: CellReturn = CellReturn::new();
static STAGE_NATIVE: HoldingSlot<CellPermit> = HoldingSlot::new();
static STAGE_BYTES: HoldingSlot<CellPermit> = HoldingSlot::new();
static STAGE_HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
static STAGE_CONTROL: [HoldingSlot<FlatPermit>; 2] = [const { HoldingSlot::new() }; 2];
static STAGE_HOLD_REQUEST: SlotRequest = SlotRequest::new();
static STAGE_MAINTENANCE: CareRequest = CareRequest::new();
static CANDIDATE_SPENDING: [InitialSpend; 2] = [const { InitialSpend::for_cells() }; 2];
static CANDIDATE_ALLOCATION: [AllocationConstruction; 2] =
    [const { AllocationConstruction::new() }; 2];
static RECOVERED_CELL: ObjectSlot<CellObject> = ObjectSlot::new();
static RECOVERED_RETURN: CellReturn = CellReturn::new();
static RECOVERED_PRIMARY: HoldingSlot<CellPermit> = HoldingSlot::new();
#[cfg(target_arch = "riscv64")]
static RECOVERED_PEER: HoldingSlot<CellPermit> = HoldingSlot::new();
static RECOVERED_BYTES: HoldingSlot<CellPermit> = HoldingSlot::new();
static CANDIDATE_MAINTENANCE: CareRequest = CareRequest::new();
static RESIDENT_MAINTENANCE: CareRequest = CareRequest::new();
static NATIVE_ACCESS: UseReceiver = UseReceiver::new();
static COPY: CareCopy = CareCopy::new();
static EVIDENCE: [ContentEvidenceIssue; 6] = [const { ContentEvidenceIssue::new() }; 6];
static PROOFS: [ContentEvidenceReceiver; 6] = [const { ContentEvidenceReceiver::new() }; 6];
static CONFIRMATIONS: [ContentConfirmation; 6] = [const { ContentConfirmation::new() }; 6];

type Maintained = CareSlice<CareControl>;

#[derive(Clone, Copy)]
struct NativeGrants {
    primary: HoldingAccess<CellPermit>,
    #[cfg(target_arch = "riscv64")]
    peer: HoldingAccess<CellPermit>,
}

impl NativeGrants {
    fn release(self, object: &Published<CellObject>, supply: &'static PendPool<CellPermit>) {
        self.primary.release().unwrap();
        cell_authority::root(supply, object, self.primary.pend_id())
            .reclaim(Fast)
            .unwrap();
        #[cfg(target_arch = "riscv64")]
        {
            self.peer.release().unwrap();
            cell_authority::root(supply, object, self.peer.pend_id())
                .reclaim(Fast)
                .unwrap();
        }
    }
}

struct Confirmation {
    decision: DecisionId,
    evidence: Evidence,
    recipient: Receiver<FlatId, ContentEvidencePermit>,
    receive: ReceiveId,
}

impl Confirmation {
    fn release(self) {
        self.evidence.release().unwrap();
        self.recipient.acknowledge(self.receive).unwrap();
    }
}

fn confirm(
    flat: &Flat,
    authority: &RecoveryHolding,
    spec: Spec,
    index: usize,
    supply: &'static PendPool<ContentEvidencePermit>,
) -> Confirmation {
    let issuer = EVIDENCE[index].claim(supply).unwrap();
    let recipient = PROOFS[index].claim().unwrap();
    let offer = flat
        .offer_content_evidence(authority, spec, &issuer, Fast)
        .unwrap();
    let (source, permit) = offer.terms(0).unwrap();
    let consent = recipient.consent(offer, 0, source, permit, Fast).unwrap();
    let request = &CONFIRMATIONS[index];
    let receipt = flat
        .confirm_content(authority, spec, &issuer, offer, consent, request, Fast)
        .unwrap();
    assert_eq!(request.observe(receipt.issue), Ok(Some(receipt)));
    let (evidence, _) = recipient.read(receipt.evidence).unwrap().unwrap();
    issuer.acknowledge(offer, [receipt.evidence]).unwrap();
    request.acknowledge(receipt).unwrap();
    Confirmation {
        decision: receipt.decision,
        evidence,
        recipient,
        receive: receipt.evidence,
    }
}

struct NativeView {
    span: SpanId,
    mapped_view: ViewId,
    access: UseId,
}

unsafe fn map(owner: &mut Custody<'_, '_>, address: u64, access: UseId) -> NativeView {
    let span = owner
        .reserve_span(limen_server::basis::nest::logical_range(range(
            address,
            address + PAGE,
        )))
        .unwrap();
    let mapped_view = unsafe {
        owner.map(
            span,
            InternalAddress::new(address),
            &NATIVE_ACCESS,
            access,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_view(mapped_view, Fast) },
        Ok(ViewProgress::Active)
    );
    NativeView {
        span,
        mapped_view,
        access,
    }
}

unsafe fn finish_unmap(owner: &mut Custody<'_, '_>, view: NativeView) {
    assert_eq!(
        unsafe { owner.advance_view(view.mapped_view, Fast) },
        Ok(ViewProgress::Removed)
    );
    owner.nest().begin_release_span(view.span).unwrap();
    owner.finish_release_span(view.span).unwrap();
}

unsafe fn drain(
    owner: &mut Custody<'_, '_>,
    flat: &Flat,
    held: HeldAt,
    round: CareId,
    view: NativeView,
) {
    let mut cursor = flat.maintenance_accesses(held, round, Fast).unwrap();
    let next = |cursor: &mut cell::UseCursor| {
        for _ in 0..=3 {
            let result = cursor.advance(Fast);
            if result != Ok(UseDiscovery::More) {
                return result;
            }
        }
        panic!("access scan exceeded paid positions");
    };
    assert_eq!(
        next(&mut cursor),
        Ok(UseDiscovery::Accepted {
            consumer: view.mapped_view.consumer(),
            access: view.access
        })
    );
    owner
        .nest()
        .locate(owner.id())
        .accept_closed_access(&mut cursor, view.mapped_view.consumer(), view.access, Fast)
        .unwrap();
    assert_eq!(next(&mut cursor), Ok(UseDiscovery::End));
    #[cfg(target_arch = "riscv64")]
    let retained = flat.recovery_span() == Ok(Some(view.span));
    #[cfg(not(target_arch = "riscv64"))]
    let retained = false;
    if retained {
        assert_eq!(
            unsafe { owner.advance_view(view.mapped_view, Fast) },
            Ok(ViewProgress::Removed)
        );
    } else {
        unsafe { finish_unmap(owner, view) };
    }
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(held, round, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
}

#[cfg(target_arch = "riscv64")]
#[inline(never)]
fn cancel_failed_copy(
    source: &Flat,
    mut read: Maintained,
    target: &Flat,
    mut write: Maintained,
) -> (Maintained, Maintained) {
    let ids = source
        .prepare_copy(read, target, write, &COPY, Fast)
        .unwrap();
    assert!(
        source
            .accept_copy(target, ids, [write.control, read.control], &COPY, Fast)
            .is_err()
    );
    source.cancel_copy(target, ids, &COPY, Fast).unwrap();
    assert_eq!(COPY.receipt(ids), Ok(Some(CareOutcome::Cancelled)));
    COPY.acknowledge(ids).unwrap();
    for ((flat, held, round), id) in [
        (source, read.held, read.round),
        (target, write.held, write.round),
    ]
    .into_iter()
    .zip(ids)
    {
        assert_eq!(
            unsafe { flat.advance_maintenance(held, round, Fast) },
            Ok(CarePhase::Quiescent { after: Some(id) })
        );
    }
    read.after = Some(ids[0]);
    write.after = Some(ids[1]);
    (read, write)
}

unsafe fn copy(source: &Flat, read: Maintained, target: &Flat, write: Maintained) -> [UseId; 2] {
    #[cfg(target_arch = "riscv64")]
    let (read, write) = cancel_failed_copy(source, read, target, write);
    let ids = source
        .prepare_copy(read, target, write, &COPY, Fast)
        .unwrap();
    source
        .accept_copy(target, ids, [read.control, write.control], &COPY, Fast)
        .unwrap();
    unsafe { COPY.copy(ids) }.unwrap();
    source.finish_copy(target, ids, &COPY, Fast).unwrap();
    assert_eq!(COPY.receipt(ids), Ok(Some(CareOutcome::Completed)));
    COPY.acknowledge(ids).unwrap();
    for ((flat, part), id) in [(source, read), (target, write)].into_iter().zip(ids) {
        assert_eq!(
            unsafe { flat.advance_maintenance(part.held, part.round, Fast) },
            Ok(CarePhase::Quiescent { after: Some(id) })
        );
    }
    ids
}

fn maintenance_done(boundary: Boundary, request: CareRequestId, result: CareResult) {
    let expected = CareReceipt {
        held: boundary.held,
        round: boundary.maintenance,
        after: boundary.after,
        result,
        taken_over: false,
    };
    assert_eq!(request.observe(), Ok(CareRequestState::Done(expected)));
    request.acknowledge(expected).unwrap();
}

unsafe fn candidate_input(
    funding: &'static InitialSpend,
    receiving: &'static AllocationConstruction,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
) -> (Handle, Revoker, AllocationId, MappedStorage<'static>) {
    let length = ByteLength::new(PAGE);
    let alignment = Alignment::new(PAGE).unwrap();
    let mut spending = None;
    let mut closing = None;
    unsafe {
        funding.publish_initial(
            allowance,
            length,
            alignment,
            Initial {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let spending = spending.unwrap();
    let request = Request::new(length, alignment, physical, None, RamPurpose::Cell).unwrap();
    let mut observations = [LookupObservation::EMPTY; 1];
    let mut lookup = allowance
        .source()
        .lookup(request, None, &mut observations)
        .unwrap();
    let candidate = loop {
        match lookup.step().unwrap() {
            Search::Candidate(candidate) => break candidate,
            Search::Pending => {}
            Search::NoRange => panic!("original candidate RAM is available"),
        }
    };
    assert_eq!(candidate.physical(), physical);
    let allocation = spending.reserve(candidate, receiving, Fast).unwrap();
    assert_eq!(spending.issue(receiving, Fast), Ok(allocation));
    let mut material = None;
    unsafe { receiving.take(&mut material) }.unwrap();
    let material = unsafe { MappedStorage::prepare(material.unwrap(), mapped(physical)) }
        .ok()
        .unwrap();
    (spending, closing.unwrap(), allocation, material)
}

unsafe fn refund(
    receiver: &CellReturn,
    cell: CellId,
    physical: PhysicalRange,
    allocation: AllocationId,
) {
    assert_eq!(receiver.observe(), Ok(Some(cell)));
    let mut retired = None;
    unsafe { receiver.retire(cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let returned = receipt.finish(Fast).unwrap();
    assert_eq!(returned.allocation, allocation);
    assert_eq!(returned.physical, physical);
    receipt.acknowledge().unwrap();
    assert_eq!(receiver.observe(), Ok(None));
}

#[inline(never)]
unsafe fn publish_stage(
    home: &CageOwner,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellStorage,
) -> (CellId, AllocationId, Published<CellObject>) {
    let (spending, closing, allocation, material) = unsafe {
        candidate_input(
            &STAGE_SPENDING,
            &STAGE_ALLOCATION,
            allowance,
            physical,
            mapped,
        )
    };
    let private = slot.create_private(spending, material, Fast).ok().unwrap();
    let id = private.id();
    let object = private
        .publish_in(home.directory(), &STAGE_CELL, &STAGE_CELL_RETURN, Fast)
        .ok()
        .unwrap();
    closing.revoke().unwrap();
    spending.release().unwrap();
    (id, allocation, object)
}

// Construction, native staging and Recoverable publication finish in their
// own frames. The resident scenario keeps only the original live handles.
#[inline(never)]
unsafe fn initialize_slots() -> (
    &'static FlatStorage,
    &'static FlatStorage,
    &'static CellStorage,
    &'static CellStorage,
) {
    let [stage_slot, recovery_slot] = unsafe { &mut *(&raw mut FLATS) };
    let [stage_slots, recovery_holdings] = unsafe { &mut *(&raw mut SLOTS) };
    let stage_slot = stage_slot.write(FlatStorage::new(stage_slots).unwrap());
    let recovery_slot = recovery_slot.write(FlatStorage::new(recovery_holdings).unwrap());
    let [stage_cell_slot, candidate_cell_slot] = unsafe { &mut *(&raw mut CELLS) };
    let [stage_access, candidate_access] = unsafe { &mut *(&raw mut ACCESSES) };
    let stage_cell_slot = stage_cell_slot.write(CellStorage::for_general(stage_access).unwrap());
    let candidate_cell_slot =
        candidate_cell_slot.write(CellStorage::for_general(candidate_access).unwrap());
    (
        stage_slot,
        recovery_slot,
        stage_cell_slot,
        candidate_cell_slot,
    )
}

struct Stage {
    flat_home: CageOwner,
    flat_position: &'static ObjectSlot<flat::FlatObject<()>>,
    publication: Published<flat::FlatObject<()>>,
    flat: Flat,
    delete: flat::FlatDelete,
    home: CageOwner,
    cell: CellId,
    allocation: AllocationId,
    object: Published<CellObject>,
    held: HeldAt,
    current: HoldingAccess<FlatPermit>,
    successor: HoldingAccess<FlatPermit>,
    request: CareRequestId,
    backing: Maintained,
}

#[inline(never)]
unsafe fn prepare_stage(
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    stage_ram: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    stage_slot: &'static FlatStorage,
    stage_cell_slot: &'static CellStorage,
    address: u64,
    bytes: ByteRange,
    store: &impl Fn(u64, u64),
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
) -> Stage {
    let page = PageOffset::new(0);
    let window = PageRange::new(page, PageOffset::new(1)).unwrap();
    let pages = PageCount::new(1);
    let granule = PageSize::new(PAGE).unwrap();
    let (home, position) = flat_home::supply!(5);
    let (stage, stage_issuer, publication, stage_delete) = stage_slot
        .publish_supervised(
            home.directory(),
            position,
            pages,
            granule,
            &STAGE_RETURN,
            Fast,
        )
        .unwrap();
    let stage_home = STAGE_HOME.create().unwrap();
    let (stage_cell, stage_allocation, stage_object) =
        unsafe { publish_stage(&stage_home, allowance, stage_ram, mapped, stage_cell_slot) };
    let stage_hold = stage_issuer
        .issue(
            &stage,
            RootSupply::new(flat_supply, &STAGE_HOLD),
            window,
            FlatRight::Hold,
            Fast,
        )
        .unwrap()
        .0;
    let stage_slot_request = STAGE_HOLD_REQUEST
        .prepare(
            SlotOperation::hold_shared(
                stage.id(),
                page,
                stage_hold.reference(),
                stage_object.publication_id(),
                stage_cell,
            ),
            Fast,
        )
        .unwrap();
    let stage_held = stage
        .hold_shared(
            page,
            &stage_object,
            stage_cell,
            stage_hold,
            stage_slot_request,
            Fast,
        )
        .unwrap();
    let held_receipt = stage_slot_request.receipt().unwrap().unwrap();
    assert_eq!(held_receipt.result, SlotResult::Held(stage_held));
    stage_slot_request.acknowledge(held_receipt).unwrap();
    stage_hold.release().unwrap();
    flat_authority::root(flat_supply, &publication, stage_hold.pend_id())
        .reclaim(Fast)
        .unwrap();
    let request = cell::UseRequest::for_admitted(
        owner.deck(),
        owner.qualification().id(),
        Rights::READ_WRITE,
    );
    let (stage_physical, _) = stage_object
        .issue_access(RootSupply::new(supply, &STAGE_NATIVE), bytes, request, Fast)
        .unwrap();
    let stage_write = NATIVE_ACCESS
        .prepare(stage_physical, bytes, request, Fast)
        .unwrap();
    let stage_view = unsafe { map(owner, address, stage_write) };
    store(address + 8, INITIAL_WORD);
    store(address + PAGE - 8, FAR_WORD);
    let [stage_current, stage_successor] = [&STAGE_CONTROL[0], &STAGE_CONTROL[1]].map(|slot| {
        stage_issuer
            .issue(
                &stage,
                RootSupply::new(flat_supply, slot),
                window,
                FlatRight::Maintain,
                Fast,
            )
            .unwrap()
            .0
    });
    let stage_request = stage
        .prepare_maintenance(
            stage_held,
            CareMode::ReadWrite,
            stage_current,
            stage_successor.reference(),
            &STAGE_MAINTENANCE,
            Fast,
        )
        .unwrap();
    stage
        .accept_maintenance(stage_held, stage_request, stage_successor, Fast)
        .unwrap();
    let stage_round = stage
        .begin_maintenance(stage_held, stage_request, stage_current, Fast)
        .unwrap();
    unsafe { drain(owner, &stage, stage_held, stage_round, stage_view) };
    stage_physical.release().unwrap();
    cell_authority::root(supply, &stage_object, stage_physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    let (stage_bytes, _) = stage_object
        .issue_access(
            RootSupply::new(supply, &STAGE_BYTES),
            bytes,
            COPY.access_request(stage_round, Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    let backing = CareSlice {
        held: stage_held,
        round: stage_round,
        after: None,
        control: stage_current.into(),
        authority: stage_bytes,
        range: bytes,
    };
    Stage {
        flat_home: home,
        flat_position: position,
        publication,
        flat: stage,
        delete: stage_delete,
        home: stage_home,
        cell: stage_cell,
        allocation: stage_allocation,
        object: stage_object,
        held: stage_held,
        current: stage_current,
        successor: stage_successor,
        request: stage_request,
        backing,
    }
}

struct Recovery {
    home: CageOwner,
    flat: Flat,
    delete: flat::FlatDelete,
    recipients: [Receiver<FlatId, flat::RecoveryPermit>; ROLES],
    receipts: [ReceiveId; RECOVERY_ROLE_COUNT],
    roles: [RecoveryHolding; ROLES],
}

#[inline(never)]
fn publish_recovery(
    recovery_slot: &'static FlatStorage,
    recovery_pages: PageCount,
    supply: &'static PendPool<flat::RecoveryPermit>,
) -> Recovery {
    let granule = PageSize::new(PAGE).unwrap();
    static RECOVERY_HOME: limen_server::basis::cage::CageStorage =
        limen_server::basis::cage::CageStorage::new();
    static mut ROOTS: limen_server::basis::cage::ObjectRoots<{ RECOVERY_ROLE_COUNT + 4 }> =
        limen_server::basis::cage::ObjectRoots::new();
    static OBJECT: limen_server::basis::cage::ObjectSlot<flat::RecoverableObject> =
        limen_server::basis::cage::ObjectSlot::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    let home = RECOVERY_HOME.create().unwrap();
    let pending = recovery_slot
        .prepare_recoverable(
            home.directory(),
            &OBJECT,
            recovery_pages,
            granule,
            false,
            unsafe { &mut *(&raw mut CONTENT) },
        )
        .unwrap_or_else(|(error, _)| panic!("Recoverable metadata: {error:?}"));
    let issuer = RECOVERY_ISSUE.claim(supply).unwrap();
    let recipients = RECOVERY_ROLES.each_ref().map(|slot| slot.claim().unwrap());
    let retirement = FlatRetirement::with_recovery(&DELETE_TARGET).unwrap();
    // The single successful claim owns this fixture's one initialization.
    let retirement = unsafe { &mut *(&raw mut RECOVERY_RETURN) }.write(retirement);
    let delete_receiver = retirement.delete_receiver().unwrap();
    let offer = pending.offer(&issuer).unwrap();
    let consents = core::array::from_fn(|position| {
        let (id, permit) = offer.terms(position).unwrap();
        if position == ROLES {
            delete_receiver.consent(offer, id, permit, Fast).unwrap()
        } else {
            recipients[position]
                .consent(offer, position, id, permit, Fast)
                .unwrap()
        }
    });
    let receipts = pending
        .publish(&issuer, offer, consents, retirement, Fast)
        .unwrap();
    let (flat, delete) = retirement.resume().unwrap().unwrap();
    let roles: [RecoveryHolding; ROLES] = core::array::from_fn(|position| {
        recipients[position]
            .read(receipts[position])
            .unwrap()
            .unwrap()
            .0
    });
    assert_eq!(
        pending.publish(&issuer, offer, consents, retirement, Fast),
        Ok(receipts)
    );
    issuer.acknowledge(offer, receipts).unwrap();
    Recovery {
        home,
        flat,
        delete,
        recipients,
        receipts,
        roles,
    }
}

/// The admitted local Nest and original coherent RAM mappings remain live.
/// This fixture runs once after both original pages have been refunded.
#[inline(never)]
pub(crate) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    nest: &'static limen_server::basis::nest::NestStorage,
    pager: pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
    #[cfg(target_arch = "riscv64")] observer: pend::HoldingAccess<
        limen_server::basis::nest::DeckPermit,
    >,
    #[cfg(target_arch = "riscv64")] peer: (
        limen_server::basis::nest::DeckId,
        pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
    ),
    allowance: &Allowance,
    physical: PhysicalRange,
    issue_material: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    address: u64,
    load: &impl Fn(u64) -> u64,
    store: &impl Fn(u64, u64),
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
    deck_supply: &'static PendPool<limen_server::basis::nest::DeckPermit>,
    delivery_supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    #[cfg(target_arch = "riscv64")] service_supplies: super::super::ServiceSupplies,
) {
    write("BEGIN recoverable flat\n");
    let before = allowance.balance().unwrap();
    let funding = unsafe { issue_supply::fund(allowance, issue_material, mapped) };
    recovery_source::closures(owner, address, funding.recovery, reserve_supply);
    use limen_server::basis::nest::Error as NestError;
    static RESERVE: HoldingSlot<NestReserve> = HoldingSlot::new();
    let domain = range(address, address + 2 * PAGE);
    let (reserve, _) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(reserve_supply, &RESERVE),
            limen_server::basis::nest::logical_range(domain),
            Fast,
        )
        .unwrap();
    let mut old_source = None;
    let boundary = physical.start().advance(ByteLength::new(PAGE)).unwrap();
    let (stage_ram, candidate_ram) = physical.split(boundary).unwrap();
    assert_eq!(candidate_ram.length(), ByteLength::new(PAGE));
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let (stage_slot, recovery_slot, stage_cell_slot, candidate_cell_slot) =
        unsafe { initialize_slots() };
    let Stage {
        flat_home,
        flat_position,
        publication: stage_publication,
        flat: stage,
        delete: stage_delete,
        home: stage_home,
        cell: stage_cell,
        allocation: stage_allocation,
        object: stage_object,
        held: stage_held,
        current: stage_current,
        successor: stage_successor,
        request: stage_request,
        mut backing,
    } = unsafe {
        prepare_stage(
            owner,
            allowance,
            stage_ram,
            mapped,
            stage_slot,
            stage_cell_slot,
            address,
            bytes,
            store,
            supply,
            flat_supply,
        )
    };
    let stage_round = backing.round;
    let stage_bytes = backing.authority;
    let recovery_pages = PageCount::new(2);
    let page = PageOffset::new(1);
    let source_range = PageOffset::new(0)
        .range(limen_treaty::model::PageCount::new(recovery_pages.get()))
        .unwrap();
    let Recovery {
        home,
        flat,
        delete,
        recipients,
        receipts,
        roles,
    } = publish_recovery(recovery_slot, recovery_pages, funding.recovery);
    let [
        authority,
        source,
        current,
        release,
        settlement_maintain,
        settlement_release,
        select,
        candidate_hold,
        history,
    ] = roles;
    let control = flat.recovery_maintenance_control(current, Fast).unwrap();
    assert!(
        flat.recovery_window(source_range, select, source, Fast)
            .is_err()
    );
    let window = flat
        .recovery_window(source_range, source, select, Fast)
        .unwrap();
    // Keep the same Flat, window, virtual address and RAM staging cell across both
    // residencies. The first Cell and its physical allocation must be returned
    // before the same physical page can back the second, independently issued Cell.
    #[cfg(target_arch = "riscv64")]
    let mut eviction = None;
    let mut previous = None;
    for cycle in 0..2 {
        let mut offer = recovery_fill::Fill {
            evidence_supply: funding.evidence,
            cell_supply: supply,
            flat: &flat,
            stage: &stage,
            backing,
            control,
            allowance,
            candidate_ram,
            mapped,
            candidate_cell_slot,
            home: home.directory(),
            candidate_hold,
            authority,
            current,
            settlement_release,
            select,
            bytes,
            page,
            deck: owner.deck(),
            #[cfg(target_arch = "riscv64")]
            peer: peer.0,
            qualification: owner.qualification().id(),
        };
        if cycle == 0 {
            let after = unsafe {
                shared_recovery::check(
                    nest,
                    owner,
                    pager,
                    #[cfg(target_arch = "riscv64")]
                    peer,
                    reserve,
                    &window,
                    &offer,
                    release,
                    settlement_maintain,
                    address,
                    load,
                )
            };
            offer.backing.after = Some(after);
        }
        let recovery_fill::Restored {
            allocation,
            cell,
            held,
            object,
            grants,
            publication,
            restored_decision,
            backing_after,
        } = {
            #[cfg(target_arch = "riscv64")]
            if let Some(evicted) = eviction.take() {
                ram_pager::restore(evicted, owner, &offer)
            } else {
                unsafe { offer.restore(cycle) }
            }
            #[cfg(not(target_arch = "riscv64"))]
            unsafe {
                offer.restore(cycle)
            }
        };
        let version = publication.version;
        let wrong_version = NonZeroU64::new(2).unwrap();
        backing.after = Some(backing_after);
        if cycle == 0 {
            recovery_publish::check(
                nest,
                owner,
                pager,
                #[cfg(target_arch = "riscv64")]
                peer,
                reserve,
                &window,
                &flat,
                held,
                publication,
                grants,
                select,
                bytes,
                address,
                wrong_version,
                load,
                deck_supply,
                #[cfg(target_arch = "riscv64")]
                reserve_supply,
                delivery_supplies,
                #[cfg(target_arch = "riscv64")]
                service_supplies,
            );
        }
        let resident_access = flat
            .select_recoverable_shared(
                held,
                publication,
                &select,
                grants.primary,
                bytes,
                cell::UseRequest::for_admitted(
                    owner.deck(),
                    owner.qualification().id(),
                    Rights::READ_WRITE,
                ),
                &NATIVE_ACCESS,
                Fast,
            )
            .unwrap();
        let resident_address = address + PAGE;
        assert!(
            flat.recovery_window(
                page.range(limen_treaty::model::PageCount::new(recovery_pages.get()))
                    .unwrap(),
                source,
                select,
                Fast
            )
            .is_err()
        );
        let resident = window.page(held, publication);
        let obsolete = window.page(
            held,
            Publication {
                version: wrong_version,
                ..publication
            },
        );
        assert_eq!(
            owner.reserve_recoverable_span(
                limen_server::basis::nest::logical_range(range(address, address + PAGE)),
                reserve,
                &window,
                Rights::READ,
                Fast
            ),
            Err(NestError::Flat(flat::Error::Scope))
        );
        let bound = owner
            .reserve_recoverable_span(
                limen_server::basis::nest::logical_range(domain),
                reserve,
                &window,
                Rights::READ,
                Fast,
            )
            .unwrap();
        assert_eq!(flat.recovery_span(), Ok(Some(bound)));
        assert_eq!(
            owner.reserve_recoverable_span(
                limen_server::basis::nest::logical_range(domain),
                reserve,
                &window,
                Rights::READ,
                Fast
            ),
            Err(NestError::Flat(flat::Error::Capacity))
        );
        if let Some(prior) = old_source {
            assert_ne!(prior, bound);
            assert_eq!(
                owner.settle_recovery_source(prior, Fast),
                Err(NestError::Gone)
            );
        }
        assert_eq!(
            unsafe {
                owner.map(
                    bound,
                    InternalAddress::new(resident_address),
                    &NATIVE_ACCESS,
                    resident_access,
                    Fast,
                )
            },
            Err(NestError::Scope)
        );
        assert_eq!(
            unsafe {
                owner.map_resident(
                    bound,
                    InternalAddress::new(resident_address),
                    &NATIVE_ACCESS,
                    resident_access,
                    &resident,
                    Fast,
                )
            },
            Err(NestError::Scope)
        );
        assert_eq!(NATIVE_ACCESS.observe(), Ok(Some(resident_access)));
        assert_eq!(
            owner.settle_recovery_source(bound, Fast),
            Err(NestError::Busy)
        );
        owner.nest().begin_release_span(bound).unwrap();
        owner.finish_release_span(bound).unwrap();
        assert_eq!(flat.recovery_span(), Ok(None));
        old_source = Some(bound);
        let span = owner
            .reserve_span(limen_server::basis::nest::logical_range(range(
                address,
                address + 2 * PAGE,
            )))
            .unwrap();
        for (destination, proposed) in [(address, &resident), (resident_address, &obsolete)] {
            assert_eq!(
                unsafe {
                    owner.map_resident(
                        span,
                        InternalAddress::new(destination),
                        &NATIVE_ACCESS,
                        resident_access,
                        proposed,
                        Fast,
                    )
                },
                Err(limen_server::basis::nest::Error::Flat(flat::Error::Scope))
            );
            assert_eq!(NATIVE_ACCESS.observe(), Ok(Some(resident_access)));
            assert_eq!(
                owner.nest().locate(owner.id()).memo_at(
                    limen_server::basis::nest::logical_address(InternalAddress::new(destination))
                ),
                Ok(None)
            );
        }
        if let Some((old_held, old_publication, old_cell, old_allocation)) = previous {
            assert_ne!(old_held, held);
            assert_ne!(old_publication, publication);
            assert_ne!(old_cell, cell);
            assert_ne!(old_allocation, allocation);
            for old in [
                window.page(old_held, old_publication),
                window.page(held, old_publication),
            ] {
                assert!(
                    unsafe {
                        owner.map_resident(
                            span,
                            InternalAddress::new(resident_address),
                            &NATIVE_ACCESS,
                            resident_access,
                            &old,
                            Fast,
                        )
                    }
                    .is_err()
                );
                assert_eq!(
                    owner.nest().locate(owner.id()).memo_at(
                        limen_server::basis::nest::logical_address(InternalAddress::new(
                            resident_address
                        ))
                    ),
                    Ok(None)
                );
                assert_eq!(NATIVE_ACCESS.observe(), Ok(Some(resident_access)));
            }
        }
        let mapped_view = unsafe {
            owner.map_resident(
                span,
                InternalAddress::new(resident_address),
                &NATIVE_ACCESS,
                resident_access,
                &resident,
                Fast,
            )
        }
        .unwrap();
        assert_eq!(
            unsafe { owner.advance_view(mapped_view, Fast) },
            Ok(ViewProgress::Active)
        );
        let first_view = NativeView {
            span,
            mapped_view,
            access: resident_access,
        };
        assert_eq!(
            load(resident_address + 8),
            if cycle == 0 {
                INITIAL_WORD
            } else {
                UPDATED_WORD
            }
        );
        assert_eq!(load(resident_address + PAGE - 8), tail_word(cycle == 1));
        if !cfg!(target_arch = "riscv64") || cycle != 0 {
            store(resident_address + 8, UPDATED_WORD);
            assert_eq!(load(resident_address + 8), UPDATED_WORD);
        }

        let resident_view = if cycle == 0 {
            #[cfg(target_arch = "riscv64")]
            {
                owner
                    .nest()
                    .begin_unmap(first_view.mapped_view.memo())
                    .unwrap();
                unsafe { finish_unmap(owner, first_view) };
                let (active, view) = ram_pager::start(
                    nest,
                    owner,
                    pager,
                    observer,
                    peer,
                    reserve,
                    &window,
                    &offer,
                    held,
                    publication,
                    grants,
                    domain,
                    resident_address,
                    deck_supply,
                    delivery_supplies,
                );
                eviction = Some(active);
                view
            }
            #[cfg(not(target_arch = "riscv64"))]
            first_view
        } else {
            owner.nest().begin_unmap(mapped_view.memo()).unwrap();
            unsafe { finish_unmap(owner, first_view) };
            let next = flat
                .select_recoverable_shared(
                    held,
                    publication,
                    &select,
                    grants.primary,
                    bytes,
                    cell::UseRequest::for_admitted(
                        owner.deck(),
                        owner.qualification().id(),
                        Rights::READ_WRITE,
                    ),
                    &NATIVE_ACCESS,
                    Fast,
                )
                .unwrap();
            let bound = owner
                .reserve_recoverable_span(
                    limen_server::basis::nest::logical_range(domain),
                    reserve,
                    &window,
                    Rights::READ_WRITE,
                    Fast,
                )
                .unwrap();
            use limen_server::basis::nest::{RecoveryAddress, RecoveryDecision, RecoveryInput};
            static ACTIVE: UseReceiver = UseReceiver::new();
            let terms = RecoveryAddress {
                deck: owner.deck(),
                span: bound,
                address: limen_server::basis::nest::logical_address(InternalAddress::new(
                    resident_address,
                )),
                access: Rights::READ,
            };
            let accepted = nest.request_recovery(terms, pager, Fast).unwrap();
            let pending = nest.request_recovery(terms, pager, Fast).unwrap();
            let access = flat
                .select_recoverable_shared(
                    held,
                    publication,
                    &select,
                    grants.primary,
                    bytes,
                    cell::UseRequest::for_admitted(
                        terms.deck,
                        owner.qualification().id(),
                        Rights::READ,
                    ),
                    &ACTIVE,
                    Fast,
                )
                .unwrap();
            let accepted_input = RecoveryInput {
                held,
                publication,
                access,
            };
            let accepted_view =
                unsafe { owner.publish_recovery(accepted, accepted_input, &ACTIVE, pager, Fast) }
                    .unwrap();
            assert_eq!(
                unsafe { owner.advance_view(accepted_view, Fast) },
                Ok(ViewProgress::Active)
            );
            assert!(nest.recovery_ready(accepted, Fast).unwrap());
            recipients[1]
                .read(receipts[1])
                .unwrap()
                .unwrap()
                .1
                .revoke()
                .unwrap();
            assert_eq!(
                recipients[1].acknowledge(receipts[1]),
                Err(pend::Error::References)
            );
            assert!(!nest.recovery_ready(accepted, Fast).unwrap());
            assert!(
                unsafe {
                    owner.publish_recovery(
                        pending,
                        RecoveryInput {
                            held,
                            publication,
                            access: next,
                        },
                        &NATIVE_ACCESS,
                        pager,
                        Fast,
                    )
                }
                .is_err()
            );
            for _ in 0..2 {
                assert_eq!(
                    owner.settle_recovery_source(bound, Fast),
                    Err(NestError::Busy)
                );
            }
            assert_eq!(
                nest.recovery_decision(pending),
                Ok(RecoveryDecision::Cancelled)
            );
            assert_eq!(
                owner.settle_recovery_source(bound, Fast),
                Err(NestError::Busy)
            );
            assert_eq!(
                unsafe { owner.advance_view(accepted_view, Fast) },
                Ok(ViewProgress::Removed)
            );
            nest.acknowledge_recovery(pending, RecoveryDecision::Cancelled)
                .unwrap();
            nest.acknowledge_recovery(
                accepted,
                RecoveryDecision::Published {
                    input: accepted_input,
                    view: accepted_view,
                    revision: 1,
                },
            )
            .unwrap();
            write(
                "PASS recovery-source-drain accepted=1 waiting=1 new-grant-denied=1 address-retained=1\n",
            );
            owner.settle_recovery_source(bound, Fast).unwrap();
            assert_eq!(flat.recovery_span(), Ok(None));
            assert_eq!(
                owner.nest().observe_span(bound).unwrap().phase,
                limen_server::basis::nest::SpanPhase::Open
            );
            assert_eq!(
                unsafe {
                    owner.map(
                        bound,
                        InternalAddress::new(resident_address),
                        &NATIVE_ACCESS,
                        next,
                        Fast,
                    )
                },
                Err(NestError::Scope)
            );
            owner.nest().begin_release_span(bound).unwrap();
            owner.finish_release_span(bound).unwrap();
            let span = owner
                .reserve_span(limen_server::basis::nest::logical_range(domain))
                .unwrap();
            assert_ne!(bound, span);
            assert!(matches!(
                unsafe {
                    owner.map_resident(
                        span,
                        InternalAddress::new(resident_address),
                        &NATIVE_ACCESS,
                        next,
                        &resident,
                        Fast,
                    )
                },
                Err(limen_server::basis::nest::Error::Flat(flat::Error::Pend(_)))
            ));
            assert_eq!(
                owner.nest().locate(owner.id()).memo_at(
                    limen_server::basis::nest::logical_address(InternalAddress::new(
                        resident_address
                    ))
                ),
                Ok(None)
            );
            assert_eq!(NATIVE_ACCESS.observe(), Ok(Some(next)));
            owner.nest().begin_release_span(span).unwrap();
            owner.finish_release_span(span).unwrap();
            // The preparation still belongs to its caller. Exercise the preexisting
            // ordinary mapping and maintenance path with that independent Cell grant.
            unsafe { map(owner, resident_address, next) }
        };
        let residency = flat
            .prepare_resident_maintenance(
                held,
                &current,
                settlement_maintain.reference(),
                &RESIDENT_MAINTENANCE,
                Fast,
            )
            .unwrap();
        flat.accept_resident_maintenance(held, residency, &settlement_maintain, Fast)
            .unwrap();
        let resident_round = flat
            .begin_resident_maintenance(held, residency, &current, Fast)
            .unwrap();
        #[cfg(target_arch = "riscv64")]
        if let Some(active) = eviction.as_ref() {
            active.retire_peer(owner);
        }
        unsafe { drain(owner, &flat, held, resident_round, resident_view) };
        grants.release(&object, supply);
        let (read, _) = object
            .issue_access(
                RootSupply::new(supply, &RECOVERED_BYTES),
                bytes,
                COPY.access_request(resident_round, Rights::READ),
                Fast,
            )
            .unwrap();
        let resident = CareSlice {
            held,
            round: resident_round,
            after: None,
            control,
            authority: read,
            range: bytes,
        };
        let saved = unsafe { copy(&flat, resident, &stage, backing) };
        read.release().unwrap();
        cell_authority::root(supply, &object, read.pend_id())
            .reclaim(Fast)
            .unwrap();
        let preserve_boundary = Boundary {
            held,
            maintenance: resident_round,
            after: Some(saved[0]),
        };
        backing.after = Some(saved[1]);
        let preserve = confirm(
            &flat,
            &authority,
            Spec {
                boundary: preserve_boundary,
                action: Action::Preserve(version),
            },
            2 * cycle + 1,
            funding.evidence,
        );
        let balance_before_release = allowance.balance().unwrap();
        assert!(
            flat.release_content(
                preserve_boundary,
                residency,
                &current,
                &select,
                preserve.decision,
                &preserve.evidence,
                Fast
            )
            .is_err()
        );
        flat.release_content(
            preserve_boundary,
            residency,
            &current,
            &release,
            preserve.decision,
            &preserve.evidence,
            Fast,
        )
        .unwrap();
        maintenance_done(preserve_boundary, residency, CareResult::Released);
        assert_eq!(flat.inspect(page), Ok(None));
        assert_eq!(allowance.balance(), Ok(balance_before_release));
        object.revoke(Fast).unwrap();
        assert_eq!(object.advance(Fast).unwrap(), ObjectProgress::Detached);
        let returned = RECOVERED_CELL.returned().unwrap().unwrap();
        let custody = returned.take().unwrap();
        assert_eq!(custody.id(), cell);
        returned.retire(Fast).unwrap();
        assert_eq!(delete.receiver().observe(), Ok(None));
        unsafe {
            refund(
                custody.placed_return().unwrap(),
                cell,
                candidate_ram,
                allocation,
            )
        };
        if cycle == 1 {
            authority.release().unwrap();
            recipients[0].acknowledge(receipts[0]).unwrap();
            assert_eq!(
                flat.inspect_content(&authority, preserve.decision, Fast),
                Err(flat::Error::Pend(pend::Error::Receiver))
            );
        }
        let preserved_decision = flat
            .inspect_content(&history, preserve.decision, Fast)
            .unwrap();
        assert_eq!(preserved_decision.state, DecisionState::Preserved(version));
        preserve.release();

        flat.acknowledge_content(&history, preserved_decision, Fast)
            .unwrap();
        flat.acknowledge_content(&history, restored_decision, Fast)
            .unwrap();
        previous = Some((held, publication, cell, allocation));
    }
    reserve.release().unwrap();
    reserve_authority::root(owner, reserve_supply, reserve.pend_id())
        .reclaim(Fast)
        .unwrap();
    pager.release().unwrap();
    write(
        "PASS recoverable-span fixed-window=1 capacity=1 source-before-span=1 stale=1 ordinary-map-denied=1\n",
    );
    let stage_boundary = Boundary {
        held: stage_held,
        maintenance: stage_round,
        after: backing.after,
    };
    stage
        .open_maintained(
            stage_held,
            stage_round,
            stage_boundary.after,
            stage_request,
            stage_current,
            Fast,
        )
        .unwrap();
    maintenance_done(stage_boundary, stage_request, CareResult::Opened);
    stage_current.release().unwrap();
    flat_authority::root(flat_supply, &stage_publication, stage_current.pend_id())
        .reclaim(Fast)
        .unwrap();
    stage_successor.release().unwrap();
    flat_authority::root(flat_supply, &stage_publication, stage_successor.pend_id())
        .reclaim(Fast)
        .unwrap();
    stage_bytes.release().unwrap();
    cell_authority::root(supply, &stage_object, stage_bytes.pend_id())
        .reclaim(Fast)
        .unwrap();
    let request =
        cell::UseRequest::for_admitted(owner.deck(), owner.qualification().id(), Rights::READ);
    let (stage_physical, _) = stage_object
        .issue_access(RootSupply::new(supply, &STAGE_NATIVE), bytes, request, Fast)
        .unwrap();
    let stage_read = NATIVE_ACCESS
        .prepare(stage_physical, bytes, request, Fast)
        .unwrap();
    let stage_view = unsafe { map(owner, address, stage_read) };
    assert_eq!(load(address + 8), UPDATED_WORD);
    assert_eq!(load(address + PAGE - 8), tail_word(true));
    flat.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(flat::RetirementProgress::Retired)
    );
    assert_eq!(flat.phase(), Ok(Phase::Retired));
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    for (position, role) in roles.into_iter().enumerate().skip(1) {
        role.release().unwrap();
        recipients[position]
            .acknowledge(receipts[position])
            .unwrap();
    }

    owner
        .nest()
        .begin_unmap(stage_view.mapped_view.memo())
        .unwrap();
    unsafe { finish_unmap(owner, stage_view) };
    stage_physical.release().unwrap();
    cell_authority::root(supply, &stage_object, stage_physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    stage_object.revoke(Fast).unwrap();
    assert_eq!(
        stage_object.advance(Fast).unwrap(),
        ObjectProgress::Detached
    );
    let returned = STAGE_CELL.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    returned.retire(Fast).unwrap();
    stage_home.begin_close().unwrap();
    assert!((0..16).any(|_| stage_home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    stage.begin_delete(stage_delete, Fast).unwrap();
    assert_eq!(
        stage.advance_retirement(stage_delete, Fast),
        Ok(flat::RetirementProgress::OriginalReturn(stage_cell))
    );
    assert_eq!(stage_delete.receiver().observe(), Ok(None));
    unsafe {
        refund(
            custody.placed_return().unwrap(),
            stage_cell,
            stage_ram,
            stage_allocation,
        )
    };
    assert_eq!(
        stage.advance_retirement(stage_delete, Fast),
        Ok(flat::RetirementProgress::Retired)
    );
    stage_delete
        .acknowledge(stage_delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
    retire_flat(&flat_home, flat_position, &stage_publication);
    unsafe { funding.finish() };
    assert_eq!(allowance.balance(), Ok(before));
    write(
        "PASS resident-roundtrip native-copies=4 same-physical=1 new-cell=1 stale-publication-denied=1 updated-bytes=1 exact-refunds=3\n",
    );
    write("PASS resident-source offset=1 version=1 revoked-reentry=1 preparation-retained=1\n");
    write(
        "PASS recoverable-flat candidate-closed=1 restore=1 resident=1 preserve=1 native-copy=4 return=3\n",
    );
}
