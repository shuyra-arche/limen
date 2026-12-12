//! The actual private stack mapping and its unmapped lower guard.
use super::{DECKS, PAGE, PRIVATE, extent, mapped, pend, tables};
use core::{mem::MaybeUninit, ptr};

use metal_riscv64::mmu::format::Descriptors;
use {
    limen_server::{
        basis::{
            cage::{CageOwner, ObjectProgress, ObjectSlot, Published},
            cell::{
                CellObject, CellPermit, CellReturn, CellStorage, PreparedCell, Rights, UseReceiver,
                UseRequest, UseStorage,
            },
            nest::{Placement, ViewId, ViewPhase, ViewProgress},
            pend::{BranchRevoker, HoldingAccess, HoldingSlot, RootSupply, initial::InitialSpend},
        },
        cross::custody::internal::Custody,
        utils::{
            allocator::treaty::{
                AllocationConstruction, AllocationId, Allowance, LookupObservation,
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::treaty::LeafAccess,
};
use {
    limen_treaty::model::{NestAddress, NestRange},
    metal::model::{Alignment, ByteOffset, ByteRange, InternalAddress, PhysicalAddress},
};

#[path = "../../../../../basis/ordinary_ram/shared.rs"]
mod ordinary_ram;

const GUARD: u64 = PRIVATE;
const STACK: u64 = GUARD + PAGE;
const BYTES: u64 = 4 * PAGE;
const SUPPLY: u64 = DECKS + 2 * PAGE;
const BACKING: u64 = 0x8463_3000;
const RAM: u64 = BACKING + PAGE;
static mut RECORDS: pend::Storage<CellPermit> = pend::Storage::new();
static mut USES: UseStorage<1> = UseStorage::new();
static mut CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static RETURN: CellReturn = CellReturn::new();
static SPEND: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static HOLDING: HoldingSlot<CellPermit> = HoldingSlot::new();
static ACCESS: UseReceiver = UseReceiver::new();

pub(super) const fn window_end() -> u64 {
    RAM + BYTES
}

pub(super) struct Funding {
    records: pend::Funding<CellPermit>,
    allowance: &'static Allowance,
}

pub(super) fn fund(allowance: &'static Allowance) -> Funding {
    let records = unsafe {
        (&mut *(&raw mut RECORDS)).fund(allowance, extent(SUPPLY, SUPPLY + 2 * PAGE), mapped)
    };
    Funding { records, allowance }
}

pub(super) struct Mapping {
    view: ViewId,
    funding: Funding,
    occupied: u64,
    _object: Published<CellObject>,
    _grant: HoldingAccess<CellPermit>,
}

// The first User argument page shares the immutable physical origin with
// this temporary ordinary writer. The successor root has no identity alias.
pub(super) const ARGUMENT_RAM: u64 = RAM;
pub(super) const ARGUMENT_WRITER: u64 = STACK;

#[path = "../../../../../basis/ordinary_ram/authority.rs"]
mod cell_authority;

const NEXT: u64 = RAM + 2 * PAGE;
static NEXT_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static NEXT_RETURN: CellReturn = CellReturn::new();

pub(super) struct ArgumentPages {
    funding: Funding,
    first: PreparedCell,
    next: PreparedCell,
    allocation: AllocationId,
    spending: limen_server::basis::pend::initial::Handle,
    closing: limen_server::basis::pend::initial::Revoker,
}

/// Bare is the original exclusive CPU borrow for both independent Plots.
/// Carry only physical dispositions across the root switch.
pub(super) fn prepare_arguments(funding: Funding) -> ArgumentPages {
    static mut NEXT_USES: UseStorage<1> = UseStorage::new();
    static mut NEXT_CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut POSITIONS: [MaybeUninit<InitialSpend>; 2] = [const { MaybeUninit::uninit() }; 2];
    static BUILD: AllocationConstruction = AllocationConstruction::new();
    let [a, b] = unsafe { &mut *(&raw mut POSITIONS) };
    let first_range = extent(RAM, NEXT);
    let next_range = extent(NEXT, window_end());
    let storage = unsafe {
        (&mut *(&raw mut CELL)).write(CellStorage::for_ordinary(&mut *(&raw mut USES)).unwrap())
    };
    let (material, handle, close) = unsafe {
        ordinary_ram::allocation::allocate(
            funding.allowance,
            first_range,
            mapped,
            a.write(InitialSpend::for_cells().within(first_range)),
            &ALLOCATION,
        )
    };
    let first = storage
        .prepare_private(handle, material, None, Fast)
        .ok()
        .unwrap();
    close.revoke().unwrap();
    handle.release().unwrap();
    let storage = unsafe {
        (&mut *(&raw mut NEXT_CELL))
            .write(CellStorage::for_ordinary(&mut *(&raw mut NEXT_USES)).unwrap())
    };
    let (material, spending, closing) = unsafe {
        ordinary_ram::allocation::allocate(
            funding.allowance,
            next_range,
            mapped,
            b.write(InitialSpend::for_cells().within(next_range)),
            &BUILD,
        )
    };
    let allocation = material.id();
    let next = storage
        .prepare_private(spending, material, None, Fast)
        .ok()
        .unwrap();
    ArgumentPages {
        funding,
        first,
        next,
        allocation,
        spending,
        closing,
    }
}

/// A single private span is reused only after both writer leaves retire.
pub(super) struct Loader {
    funding: Funding,
    first: Published<CellObject>,
    next: Option<PreparedCell>,
    allocation: AllocationId,
    spending: limen_server::basis::pend::initial::Handle,
    closing: limen_server::basis::pend::initial::Revoker,
    reserved: limen_server::basis::nest::SpanId,
    leaf: PhysicalAddress,
}

impl ArgumentPages {
    pub(super) fn writer(
        self,
        tree: &mut tables::Owner,
        custody: &mut Custody<'_, '_>,
        cage: &CageOwner,
    ) -> ArgumentWriter {
        // The final root has no equal-address or Direct write alias.
        let first = unsafe { self.first.confirm_closed() }
            .publish_in(cage.directory(), &OBJECT, &RETURN, Fast)
            .ok()
            .unwrap();
        let range = span(STACK, STACK + 2 * PAGE);
        let reserved = custody.reserve_span(range).unwrap();
        let address = InternalAddress::new(STACK);
        let (branch, leaf) = tree.prepare_path(address);
        unsafe {
            custody
                .supply_paths(reserved, range, &[branch], Fast)
                .unwrap();
            custody.advance_supply(Fast).unwrap();
        }
        Loader {
            funding: self.funding,
            first,
            next: Some(self.next),
            allocation: self.allocation,
            spending: self.spending,
            closing: self.closing,
            reserved,
            leaf,
        }
        .issue(custody, None, &HOLDING, &ACCESS)
    }
}

impl Loader {
    fn issue(
        self,
        custody: &mut Custody<'_, '_>,
        next: Option<&Published<CellObject>>,
        holding: &'static HoldingSlot<CellPermit>,
        receiver: &'static UseReceiver,
    ) -> ArgumentWriter {
        let offset = if next.is_some() { 2 * PAGE } else { 0 };
        let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
        let request = UseRequest::for_admitted(
            custody.context(),
            custody.qualification().id(),
            Rights::READ_WRITE,
        );
        let (grant, revoke) = next
            .unwrap_or(&self.first)
            .issue_access(
                RootSupply::new(self.funding.records.pend, holding),
                bytes,
                request,
                Fast,
            )
            .unwrap();
        let access = receiver.prepare(grant, bytes, request, Fast).unwrap();
        let view = unsafe {
            custody.map(
                self.reserved,
                InternalAddress::new(STACK),
                receiver,
                access,
                Fast,
            )
        }
        .unwrap();
        assert!((0..8).any(
            |_| unsafe { custody.advance_projection(view, Fast) }.unwrap() == ViewProgress::Active
        ));
        for n in 0..2 {
            let pa = PhysicalAddress::new(RAM + offset + n * PAGE);
            let expected = tables::FORMAT.leaf(pa, 0, LeafAccess::ReadWrite).unwrap();
            assert_eq!(self.descriptor(n) & !0xc0, expected & !0xc0);
        }
        ArgumentWriter {
            loader: self,
            view,
            grant,
            revoke,
        }
    }

    fn descriptor(&self, n: u64) -> u64 {
        let index = tables::FORMAT
            .index(InternalAddress::new(STACK + n * PAGE), 0)
            .unwrap();
        unsafe {
            ptr::with_exposed_provenance::<u64>(self.leaf.get() as usize)
                .add(index)
                .read_volatile()
        }
    }

    /// Issue independent backing to a later Loader after Seal. It exercises
    /// the same custody, never the former Boot writer or a Shared edit.
    pub(super) fn successor(mut self, custody: &mut Custody<'_, '_>) -> Self {
        use limen_treaty::start::{Description, Start, Workspace};
        static NEXT_HOLDING: HoldingSlot<CellPermit> = HoldingSlot::new();
        static RECEIVER: UseReceiver = UseReceiver::new();
        static HOME: limen_server::basis::cage::CageStorage =
            limen_server::basis::cage::CageStorage::new();
        let home = HOME.create().unwrap();
        let next = self.next.take().unwrap();
        let id = next.id();
        let object = unsafe { next.confirm_closed() }
            .publish_in(home.directory(), &NEXT_OBJECT, &NEXT_RETURN, Fast)
            .ok()
            .unwrap();
        let writer = self.issue(custody, Some(&object), &NEXT_HOLDING, &RECEIVER);
        let root = writer.grant.pend_id();
        {
            let bytes = unsafe {
                core::slice::from_raw_parts_mut(
                    ptr::with_exposed_provenance_mut(STACK as usize),
                    2 * PAGE as usize,
                )
            };
            bytes.fill(0);
            let descriptor = Description {
                clock_domain: 1,
                handles: &[],
                routes: &[],
                arguments: b"successor",
            };
            let len = descriptor
                .write(
                    bytes,
                    Workspace {
                        handles: &mut [],
                        identities: &mut [],
                    },
                )
                .unwrap();
            let read = Start::read(
                &bytes[..len],
                Workspace {
                    handles: &mut [],
                    identities: &mut [],
                },
            )
            .unwrap();
            assert_eq!(read.arguments(), b"successor");
        }
        let loader = writer.retire(custody);
        object.revoke(Fast).unwrap();
        assert!((0..32).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = NEXT_OBJECT.returned().unwrap().unwrap();
        returned.take().unwrap().release(Fast).ok().unwrap();
        cell_authority::root(loader.funding.records.pend, &object, root)
            .reclaim(Fast)
            .unwrap();
        returned.retire(Fast).unwrap();
        let mut retired = None;
        unsafe { NEXT_RETURN.retire(id, &mut retired, Fast) }.unwrap();
        loader.refund(retired.unwrap());
        home.begin_close().unwrap();
        assert!((0..32).any(|_| home.advance_close(Fast).unwrap()
            == limen_server::basis::cage::CloseProgress::Retired));
        loader
    }

    fn refund(&self, retired: limen_server::utils::allocator::treaty::Retired) {
        static REISSUE: AllocationConstruction = AllocationConstruction::new();
        let allowance = self.funding.allowance;
        let before = allowance.balance().unwrap().occupied().get();
        let mut receipt = None;
        unsafe { retired.begin_return(&mut receipt) }.ok().unwrap();
        let receipt = receipt.unwrap();
        let done = receipt.finish(Fast).unwrap();
        assert_eq!(done.allocation, self.allocation);
        assert_eq!(done.physical, extent(NEXT, window_end()));
        receipt.acknowledge().unwrap();
        let balance = allowance.balance().unwrap();
        assert_eq!(balance.occupied().get() + 2 * PAGE, before);
        let new = self
            .spending
            .allocate(
                done.physical,
                Alignment::new(2 * PAGE).unwrap(),
                &REISSUE,
                &mut [LookupObservation::EMPTY; 2],
                Fast,
            )
            .unwrap();
        assert_ne!(new, self.allocation);
        let mut plot = None;
        unsafe { REISSUE.take(&mut plot) }.unwrap();
        self.closing.revoke().unwrap();
        self.spending.release().unwrap();
        // This reissue never acquired a CPU or device mapping.
        let mut receipt = None;
        unsafe { plot.unwrap().retire().begin_return(&mut receipt) }
            .ok()
            .unwrap();
        let receipt = receipt.unwrap();
        assert_eq!(receipt.finish(Fast).unwrap().allocation, new);
        receipt.acknowledge().unwrap();
        assert_eq!(allowance.balance().unwrap(), balance);
        metal::boot::treaty::write(
            "PASS independent Loader Cell refunded, exact physical range reissued and returned\n",
        );
    }
}

pub(super) struct ArgumentWriter {
    loader: Loader,
    view: ViewId,
    grant: HoldingAccess<CellPermit>,
    revoke: BranchRevoker,
}

impl ArgumentWriter {
    pub(super) fn retire(self, custody: &mut Custody<'_, '_>) -> Loader {
        custody.nest().begin_unmap(self.view.mapping()).unwrap();
        assert!((0..8).any(
            |_| unsafe { custody.advance_projection(self.view, Fast) }.unwrap()
                == ViewProgress::Removed
        ));
        self.revoke.revoke().unwrap();
        self.grant.release().unwrap();
        assert_eq!(self.loader.descriptor(0), 0);
        assert_eq!(self.loader.descriptor(1), 0);
        self.loader
    }
}

fn span(start: u64, end: u64) -> NestRange {
    NestRange::new(NestAddress::new(start), NestAddress::new(end)).unwrap()
}

#[inline(never)]
pub(super) fn check(
    tree: &mut tables::Owner,
    custody: &mut Custody<'_, '_>,
    funding: Funding,
    cage: &CageOwner,
) -> Mapping {
    let (reserved, payload) = custody
        .reserve_stack(span(GUARD, STACK + BYTES), BYTES)
        .unwrap();
    assert_eq!(payload, span(STACK, STACK + BYTES));
    assert_eq!(
        custody.missing_table(reserved, InternalAddress::new(GUARD), Fast),
        Err(limen_server::basis::nest::Error::Scope)
    );
    let stack = span(STACK, STACK + BYTES);
    let address = InternalAddress::new(STACK);
    assert_eq!(custody.missing_table(reserved, address, Fast), Ok(Some(1)));
    let (branch, leaf) = tree.prepare_path(address);
    unsafe {
        custody
            .supply_paths(reserved, stack, &[branch], Fast)
            .unwrap();
        custody.advance_supply(Fast).unwrap();
    }
    assert_eq!(custody.missing_table(reserved, address, Fast), Ok(None));
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        tree.charged + 2 * PAGE
    );

    let storage = unsafe {
        (&mut *(&raw mut CELL)).write(CellStorage::for_ordinary(&mut *(&raw mut USES)).unwrap())
    };
    let before = funding.allowance.balance().unwrap().occupied().get();
    let physical = extent(RAM, RAM + BYTES);
    let (object, cell, _) = unsafe {
        ordinary_ram::publish_shared(
            funding.allowance,
            physical,
            mapped,
            storage,
            &SPEND,
            &ALLOCATION,
            cage,
            &OBJECT,
            &RETURN,
            None,
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(BYTES)).unwrap();
    let request = UseRequest::for_admitted(
        custody.context(),
        custody.qualification().id(),
        Rights::READ_WRITE,
    );
    let (grant, _) = object
        .issue_access(
            RootSupply::new(funding.records.pend, &HOLDING),
            bytes,
            request,
            Fast,
        )
        .unwrap();
    let access = ACCESS.prepare(grant, bytes, request, Fast).unwrap();
    let view = unsafe { custody.map(reserved, address, &ACCESS, access, Fast) }.unwrap();
    assert!((0..8).any(|_| {
        unsafe { custody.advance_projection(view, Fast) }.unwrap() == ViewProgress::Active
    }));
    let memo = custody
        .nest()
        .memo_at(custody.id(), NestAddress::new(STACK))
        .unwrap()
        .unwrap();
    assert_eq!(memo.id, view.mapping());
    assert_eq!(memo.range, stack);
    assert_eq!(memo.placement, Placement::Reserved(reserved));
    assert_eq!(memo.target.cell, cell);
    assert_eq!(memo.target.bytes, bytes);
    let use_state = custody.nest().observe_view(view).unwrap();
    assert_eq!(use_state.phase, ViewPhase::Active);
    assert_eq!(use_state.rights, Rights::READ_WRITE);
    assert_eq!(use_state.access, access);
    assert_eq!(
        funding.allowance.balance().unwrap().occupied().get(),
        before + BYTES
    );

    // Read the real retained leaf table through its original Normal RAM
    // relationship. RV64 may update A/D on valid leaves; no software editor
    // or second processor is active during these observations.
    let descriptor = |va| {
        let index = tables::FORMAT.index(InternalAddress::new(va), 0).unwrap();
        unsafe {
            ptr::with_exposed_provenance::<u64>(leaf.get() as usize)
                .add(index)
                .read_volatile()
        }
    };
    assert_eq!(descriptor(GUARD), 0);
    unsafe { super::witness::expect_unmapped(GUARD) };
    assert_eq!(descriptor(STACK + BYTES), 0);
    for offset in (0..BYTES).step_by(PAGE as usize) {
        let va = STACK + offset;
        let pa = PhysicalAddress::new(RAM + offset);
        let expected = tables::FORMAT.leaf(pa, 0, LeafAccess::ReadWrite).unwrap();
        const AD: u64 = 0b1100_0000;
        assert_eq!(descriptor(va) & !AD, expected & !AD);
        let pointer = ptr::with_exposed_provenance_mut::<u64>(va as usize);
        // Cell retains the physical origin but only View owns access. No
        // Rust reference through the equal-address alias is live.
        unsafe {
            assert_eq!(pointer.read_volatile(), 0);
            pointer.write_volatile(va);
            assert_eq!(pointer.read_volatile(), va);
            pointer.write_volatile(0);
        }
    }
    assert_eq!(
        custody
            .nest()
            .memo_at(custody.id(), NestAddress::new(GUARD))
            .unwrap(),
        None
    );
    Mapping {
        view,
        funding,
        occupied: before + BYTES,
        _object: object,
        _grant: grant,
    }
}

impl Mapping {
    fn check_retained(&self, nest: &limen_server::basis::nest::Nest) {
        assert_eq!(
            nest.observe_view(self.view).unwrap().phase,
            ViewPhase::Active
        );
        assert_eq!(
            self.funding.allowance.balance().unwrap().occupied().get(),
            self.occupied
        );
    }
}

#[path = "../../../material/kernel_unit.rs"]
mod execution;
pub(super) use execution::{ResidentCustody, run};
