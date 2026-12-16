//! Paid ordinary private stack and native Guard in the owned UEFI root.
use core::{mem::MaybeUninit, ptr};
#[cfg(target_arch = "aarch64")]
use metal_aarch64::mmu::format::Descriptors;
#[cfg(target_arch = "x86_64")]
use metal_x86_64::mmu::format::Descriptors;
use {
    limen_server::{
        basis::{
            cage::{CageOwner, ObjectSlot, Published},
            cell::{
                CellObject, CellPermit, CellReturn, CellStorage, Rights, UseReceiver, UseRequest,
                UseStorage,
            },
            nest::{NestStorage, Placement, ViewId, ViewPhase, ViewProgress},
            pend::{HoldingAccess, HoldingSlot, RootSupply, initial::InitialSpend},
        },
        cross::custody::internal::Custody,
        utils::{
            allocator::treaty::{AllocationConstruction, Allowance},
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::treaty::{LeafAccess, Memory, Privilege},
};
use {
    limen_treaty::model::{NestAddress, NestRange},
    metal::model::{
        Alignment, ByteLength, ByteOffset, ByteRange, InternalAddress, PhysicalAddress,
        PhysicalRange,
    },
};

use super::super::PAGE;
use super::{
    memory::{extent, mapped},
    native, pend, tables,
};
pub(super) const GUARD: u64 = 1 << 39;
const STACK: u64 = GUARD + PAGE as u64;
const BYTES: u64 = 4 * PAGE as u64;

#[path = "../../../material/kernel_unit.rs"]
mod execution;
#[path = "../../../../../basis/ordinary_ram/shared.rs"]
mod ordinary_ram;
pub(super) use execution::run;

static mut RECORDS: pend::Storage<CellPermit> = pend::Storage::new();
static mut USES: UseStorage<1> = UseStorage::new();
static mut CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
static OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static RETURN: CellReturn = CellReturn::new();
static SPEND: InitialSpend = InitialSpend::for_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static HOLDING: HoldingSlot<CellPermit> = HoldingSlot::new();
static ACCESS: UseReceiver = UseReceiver::new();

pub(super) struct Mapping {
    view: ViewId,
    allowance: &'static Allowance,
    occupied: u64,
    _object: Published<CellObject>,
    _grant: HoldingAccess<CellPermit>,
    _grant_supply: pend::Funding<CellPermit>,
}

impl Mapping {
    fn check_retained(&self, nest: &NestStorage) {
        assert_eq!(
            nest.observe_view(self.view).unwrap().phase,
            ViewPhase::Active
        );
        assert_eq!(
            self.allowance.balance().unwrap().occupied().get(),
            self.occupied
        );
    }
}

fn span(start: u64, end: u64) -> NestRange {
    NestRange::new(NestAddress::new(start), NestAddress::new(end)).unwrap()
}

#[inline(never)]
pub(super) fn map(
    custody: &mut Custody<'_, '_>,
    tree: &mut tables::Tree,
    window: PhysicalRange,
    format: native::Format,
    cage: &CageOwner,
    first: u64,
) -> Mapping {
    let start = window.start().get();
    let page = PAGE as u64;
    let occupied = tree.allowance.balance().unwrap().occupied().get() + 9 * page;
    let range = |first, end| extent(start + first * page, start + end * page);
    let stack = span(STACK, STACK + BYTES);
    let address = InternalAddress::new(STACK);
    let (reserved, payload) = custody
        .reserve_stack(span(GUARD, STACK + BYTES), BYTES)
        .unwrap();
    assert_eq!(payload, span(STACK, STACK + BYTES));
    assert_eq!(
        custody.missing_table(reserved, InternalAddress::new(GUARD), Fast),
        Err(limen_server::basis::nest::Error::Scope)
    );
    assert_eq!(custody.missing_table(reserved, address, Fast), Ok(Some(2)));
    let nodes = [0, 1, 2].map(|level| unsafe {
        tree.prepare_node(
            native::internal(format),
            level,
            range(first + level as u64, first + level as u64 + 1),
        )
    });
    for level in [1, 2] {
        let parent = nodes[level];
        let child = nodes[level - 1];
        parent
            .store
            .link_child(
                parent.id,
                format.index(address, level).unwrap(),
                child.store,
                child.id,
                Fast,
            )
            .unwrap();
    }
    let top = nodes[2];
    unsafe {
        custody
            .supply_paths(reserved, stack, &[(top.store, top.id)], Fast)
            .unwrap();
        custody.advance_supply(Fast).unwrap();
    }
    assert_eq!(custody.missing_table(reserved, address, Fast), Ok(None));

    let grant_supply = unsafe {
        (&mut *(&raw mut RECORDS)).fund(tree.allowance, range(first + 3, first + 5), mapped)
    };
    let physical = PhysicalAddress::new(start + (first + 5) * page)
        .align_up(Alignment::new(BYTES).unwrap())
        .unwrap()
        .range(ByteLength::new(BYTES))
        .unwrap();
    assert!(window.covers(physical));
    let storage = unsafe {
        (&mut *(&raw mut CELL)).write(CellStorage::for_general(&mut *(&raw mut USES)).unwrap())
    };
    let (object, cell, _) = unsafe {
        ordinary_ram::publish_shared(
            tree.allowance,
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
        custody.deck(),
        custody.qualification().id(),
        Rights::READ_WRITE,
    );
    let (grant, _) = object
        .issue_access(
            RootSupply::new(grant_supply.pend, &HOLDING),
            bytes,
            request,
            Fast,
        )
        .unwrap();
    let access = ACCESS.prepare(grant, bytes, request, Fast).unwrap();
    let view = unsafe { custody.map(reserved, address, &ACCESS, access, Fast) }.unwrap();
    assert!(
        (0..8)
            .any(|_| unsafe { custody.advance_view(view, Fast) }.unwrap() == ViewProgress::Active)
    );
    let memo = custody
        .nest()
        .locate(custody.id())
        .memo_at(NestAddress::new(STACK))
        .unwrap()
        .unwrap();
    assert_eq!(memo.id, view.memo());
    assert_eq!(memo.range, stack);
    assert_eq!(memo.placement, Placement::Reserved(reserved));
    assert_eq!(memo.target.cell, cell);
    assert_eq!(memo.target.bytes, bytes);
    let observed = custody.nest().observe_view(view).unwrap();
    assert_eq!(observed.rights, Rights::READ_WRITE);
    assert_eq!(observed.access, access);

    let leaf = nodes[0];
    let physical_leaf = leaf.store.material(leaf.id).unwrap().1.start().get();
    let descriptor = |va| {
        let index = format.index(InternalAddress::new(va), 0).unwrap();
        // Original table pages are reachable in the borrowed identity path.
        // Only the native walker may set A/D while these reads are taken.
        unsafe {
            ptr::with_exposed_provenance::<u64>(physical_leaf as usize)
                .add(index)
                .read_volatile()
        }
    };
    assert_eq!(descriptor(GUARD), 0);
    assert_eq!(descriptor(STACK + BYTES), 0);
    unsafe { native::expect_unmapped(GUARD as usize) };
    for offset in (0..BYTES).step_by(PAGE) {
        let va = STACK + offset;
        let pa = PhysicalAddress::new(physical.start().get() + offset);
        let expected = format
            .leaf(
                pa,
                0,
                Privilege::Kernel,
                LeafAccess::ReadWrite,
                Memory::Normal,
            )
            .unwrap();
        #[cfg(target_arch = "x86_64")]
        const AD: u64 = 0b0110_0000;
        #[cfg(target_arch = "aarch64")]
        const AD: u64 = 0;
        assert_eq!(descriptor(va) & !AD, expected & !AD);
        // View has the sole access; no physical-alias Rust borrow is live.
        let pointer = ptr::with_exposed_provenance_mut::<u64>(va as usize);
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
            .locate(custody.id())
            .memo_at(NestAddress::new(GUARD))
            .unwrap(),
        None
    );

    let mapping = Mapping {
        view,
        allowance: tree.allowance,
        occupied,
        _object: object,
        _grant: grant,
        _grant_supply: grant_supply,
    };
    mapping.check_retained(custody.nest());
    mapping
}
