//! The actual private stack mapping and its unmapped lower guard.
use super::{DECKS, PAGE, PRIVATE, extent, mapped, pool, retirement, tables};
use core::{mem::MaybeUninit, ptr};
use guest::Boot;
use metal_riscv64::mmu::format::Descriptors;
use {
    limen_server::{
        basis::{
            cage::{CageOwner, ObjectSlot, Published},
            cell::{
                CellObject, CellPermit, CellReturn, CellStorage, Rights, UseReceiver, UseRequest,
                UseStorage,
            },
            nest::{Placement, ViewId, ViewPhase, ViewProgress},
            pend::{
                BranchRevoker, HoldingAccess, HoldingSlot, Pend, PendPool, RootSupply,
                initial::InitialSpend,
            },
        },
        cross::custody::internal::Custody,
        utils::{
            allocator::treaty::{
                AllocationConstruction, Allowance, Config,
                pool::{GroupReceipt, GroupSlot, Pool, Stable},
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::treaty::LeafAccess,
};
use {
    limen_treaty::model::{NestAddress, NestRange},
    metal::model::{ByteLength, ByteOffset, ByteRange, InternalAddress, PhysicalAddress},
};

#[path = "../../../../../basis/ordinary_ram/shared.rs"]
mod ordinary_ram;

const GUARD: u64 = PRIVATE;
const STACK: u64 = GUARD + PAGE;
const BYTES: u64 = 4 * PAGE;
const SUPPLY: u64 = DECKS + 2 * PAGE;
const BACKING: u64 = 0x8463_3000;
const RAM: u64 = BACKING + PAGE;
type Records = Stable<Pend<CellPermit>>;
static mut GROUP: [GroupSlot<'static, Records>; 1] = [GroupSlot::EMPTY];
static mut POOL: MaybeUninit<Pool<'static, Records>> = MaybeUninit::uninit();
static mut GRANTS: MaybeUninit<PendPool<CellPermit>> = MaybeUninit::uninit();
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
    grants: &'static PendPool<CellPermit>,
    allowance: Allowance,
    _grant_allowance: Allowance,
    _grant_receipt: GroupReceipt,
}

pub(super) fn fund(boot: &Boot<'_>) -> Funding {
    let (mut allocation, mut grant_allowance, mut receipt) = (None, None, None);
    let (records, _, _) = unsafe {
        pool::install_at(
            boot,
            SUPPLY,
            &mut *(&raw mut GROUP),
            &mut allocation,
            &mut grant_allowance,
            &mut receipt,
        )
    };
    let edges = unsafe { (&*(&raw const super::EDGE_POOL)).assume_init_ref() };
    let records = unsafe { (&mut *(&raw mut POOL)).write(records) };
    let grants = unsafe { (&mut *(&raw mut GRANTS)).write(PendPool::new(records, edges)) };

    let physical = extent(BACKING, window_end());
    let evidence = retirement(boot, physical);
    let mut descriptions = [None];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut descriptions)
        .unwrap();
    assert!(
        regions
            .entries()
            .map(|region| region.physical)
            .eq([physical])
    );
    let config = Config {
        granule: ByteLength::new(PAGE),
        maximum: ByteLength::new(BYTES),
        regions: 1,
        grains: physical.length().as_usize().unwrap() / PAGE as usize,
        roots: 1,
        allocations: 1,
        returns: 2,
        allowances: 1,
        edits: 32,
    };
    assert!(config.layout().unwrap().size() <= PAGE as usize);
    let mut allowance = None;
    unsafe {
        regions.allocator(
            &mut Some(mapped(extent(BACKING, RAM))),
            config,
            BYTES,
            &mut allowance,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    Funding {
        grants,
        allowance: allowance.unwrap(),
        _grant_allowance: grant_allowance.unwrap(),
        _grant_receipt: receipt.unwrap(),
    }
}

pub(super) struct Mapping {
    view: ViewId,
    funding: Funding,
    _object: Published<CellObject>,
    _grant: HoldingAccess<CellPermit>,
}

// The first User argument page shares the immutable physical origin with
// this temporary ordinary writer. The successor root has no identity alias.
pub(super) const ARGUMENT_RAM: u64 = RAM;
pub(super) const ARGUMENT_WRITER: u64 = STACK;

pub(super) struct ArgumentPages {
    funding: Funding,
    object: Published<CellObject>,
}

pub(super) fn prepare_arguments(funding: Funding, cage: &CageOwner) -> ArgumentPages {
    let storage = unsafe {
        (&mut *(&raw mut CELL)).write(CellStorage::for_ordinary(&mut *(&raw mut USES)).unwrap())
    };
    let (object, _, _) = unsafe {
        ordinary_ram::publish_shared(
            &funding.allowance,
            extent(RAM, RAM + BYTES),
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
    ArgumentPages { funding, object }
}

/// One retained private writer span. Neither half of this Cell is part of
/// writable Direct. Each issue owns only its own two-page subrange.
pub(super) struct Loader {
    pages: ArgumentPages,
    reserved: limen_server::basis::nest::SpanId,
    leaf: PhysicalAddress,
}

impl ArgumentPages {
    pub(super) fn writer(
        self,
        tree: &mut tables::Owner,
        custody: &mut Custody<'_, '_>,
    ) -> ArgumentWriter {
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
            pages: self,
            reserved,
            leaf,
        }
        .issue(custody, 0, &HOLDING, &ACCESS)
    }
}

impl Loader {
    fn issue(
        self,
        custody: &mut Custody<'_, '_>,
        offset: u64,
        holding: &'static HoldingSlot<CellPermit>,
        receiver: &'static UseReceiver,
    ) -> ArgumentWriter {
        let bytes =
            ByteRange::new(ByteOffset::new(offset), ByteOffset::new(offset + 2 * PAGE)).unwrap();
        let request = UseRequest::for_admitted(
            custody.context(),
            custody.qualification().id(),
            Rights::READ_WRITE,
        );
        let (grant, revoke) = self
            .pages
            .object
            .issue_access(
                RootSupply::new(self.pages.funding.grants, holding),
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
    pub(super) fn successor(self, custody: &mut Custody<'_, '_>) -> Self {
        use limen_treaty::start::{Description, Start, Workspace};
        static NEXT: HoldingSlot<CellPermit> = HoldingSlot::new();
        static RECEIVER: UseReceiver = UseReceiver::new();
        let writer = self.issue(custody, 2 * PAGE, &NEXT, &RECEIVER);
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
        writer.retire(custody)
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
    let physical = extent(RAM, RAM + BYTES);
    let (object, cell, _) = unsafe {
        ordinary_ram::publish_shared(
            &funding.allowance,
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
            RootSupply::new(funding.grants, &HOLDING),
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
    assert_eq!(funding.allowance.balance().unwrap().occupied().get(), BYTES);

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
            BYTES
        );
    }
}

#[path = "../../../material/kernel_unit.rs"]
mod execution;
pub(super) use execution::{ResidentCustody, run};
