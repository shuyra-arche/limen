//! An ordinary Mapping with one CPU view and one offline device descriptor.
use super::*;
use limen_server::{
    basis::{
        cell::{self, AccessPreparation, AccessRequest, AccessStorage, CellConstruction, Rights},
        nest::{MappingRetirement, Placement, ProjectionProgress},
    },
    metal::memory::mmu::{
        external::iommu::{table::FrozenTree, translation::Sv39},
        table::{TableBranch, TableStore},
    },
};
use limen_treaty::model::{ByteOffset, ByteRange};

const ADDRESS: u64 = PEND_BASE + 3 * PAGE;
type Table = TableStore<CellPage, Sv39>;
type Link = TableBranch<CellPage, Sv39>;
static mut NODES: [MaybeUninit<Table>; 3] = [const { MaybeUninit::uninit() }; 3];
static mut LINKS: [[Link; 1]; 3] = [const { [Link::EMPTY] }; 3];
static BUILD: [AllocationConstruction; 3] = [const { AllocationConstruction::new() }; 3];
static CELLS: [CellSlot; 3] = [const { CellSlot::new() }; 3];

fn empty_path(tree: &Tree<'_>, format: Sv39) -> (FrozenTree<CellPage>, *const u64) {
    let pages = [0, 1, 2].map(|level| {
        let page = tree.table_page(TABLE_SLOTS + level, &BUILD[level]);
        let storage = unsafe { &mut *(&raw mut NODES).cast::<MaybeUninit<Table>>().add(level) };
        let links = unsafe { &mut *(&raw mut LINKS).cast::<[Link; 1]>().add(level) };
        let store = storage
            .write(Table::for_level(format, level, &mut links[..usize::from(level != 0)]).unwrap());
        let id = publish_table_cell(store, &CELLS[level], tree.handle, page, Fast)
            .ok()
            .unwrap();
        store.prepare(id, Fast).unwrap();
        store.accept(id, Fast).unwrap();
        store.initialize(id, Fast).unwrap();
        (&*store, id)
    });
    let [(leaf, l), (middle, m), (root, r)] = pages;
    let index = |shift: u32| ((ADDRESS >> shift) & 511) as usize;
    middle.link_child(m, index(21), leaf, l, Fast).unwrap();
    root.link_child(r, index(30), middle, m, Fast).unwrap();
    let pte = (leaf.material(l).unwrap().1.start().get() as *const u64).wrapping_add(index(12));
    (FrozenTree::prepare(root, r, Fast).unwrap(), pte)
}

pub(super) fn check(
    nest: &Nest,
    owner: &mut LocalNest<'_, '_>,
    tree: &Tree<'_>,
    format: Sv39,
    source: &'static nest::RequesterSlot,
    prior: nest::RequesterSlotId,
) {
    static ADMIN: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    static PROJECT: DirectSlot<nest::ContextPermit> = DirectSlot::new();
    static SOURCE: CellConstruction = CellConstruction::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static PRIMARY: AccessPreparation = AccessPreparation::new();
    static DEVICE: AccessPreparation = AccessPreparation::new();
    static mut ACCESSES: AccessStorage<3> = AccessStorage::new();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    static RECEIPT: MappingRetirement = MappingRetirement::new();
    let before = tree.allowance.balance().unwrap();
    let (root, pte) = empty_path(tree, format);
    let (context, admin, _) =
        unsafe { owner.create_projectable_device_context(root, &ADMIN, Fast) }
            .ok()
            .unwrap();
    let (grant, revoke) = owner
        .derive_context(admin, &PROJECT, nest::ContextRights::Project, Fast)
        .unwrap();
    let start = BASE + (PAGES as u64 - 2) * PAGE;
    let range = extent(start, start + 2 * PAGE);
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_cells(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (cell, allocation) = unsafe {
        mapping::publish_data(
            tree.allowance,
            range,
            mapped,
            slot,
            &SPEND,
            &ALLOCATION,
            &SOURCE,
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let other = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let va = InternalAddress::new(ADDRESS);
    let prepare = |bytes, request| SOURCE.prepare(cell, bytes, request, &DEVICE, Fast).unwrap();
    let device_access = |id| AccessRequest::for_requester(context, id, Rights::READ);
    let wrong_cpu = prepare(bytes, device_access(source.id()));
    assert_eq!(
        unsafe { owner.map(Placement::Standalone, va, &DEVICE, wrong_cpu, Fast) },
        Err(nest::Error::Cell(cell::Error::Scope))
    );
    DEVICE.cancel(wrong_cpu, Fast).unwrap();
    let primary = SOURCE
        .prepare(
            cell,
            bytes,
            AccessRequest::for_context(owner.context(), Rights::READ_WRITE),
            &PRIMARY,
            Fast,
        )
        .unwrap();
    let mapping = unsafe { owner.map(Placement::Standalone, va, &PRIMARY, primary, Fast) }.unwrap();
    let inline = mapping.projection();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let wrong_audience = nest::Error::Cell(cell::Error::Scope);
    for (range, request, expected) in [
        (
            bytes,
            AccessRequest::for_context(context, Rights::READ),
            wrong_audience,
        ),
        (bytes, device_access(prior), wrong_audience),
        (other, device_access(source.id()), nest::Error::Scope),
    ] {
        let access = prepare(range, request);
        assert_eq!(
            owner.project_device(mapping, context, grant, source.id(), &DEVICE, access, Fast),
            Err(expected)
        );
        assert_eq!(DEVICE.observe(), Ok(Some(access)));
        DEVICE.cancel(access, Fast).unwrap();
        assert_eq!(unsafe { pte.read_volatile() }, 0);
    }
    let project = |owner: &mut LocalNest<'_, '_>, permit| {
        let access = prepare(bytes, device_access(source.id()));
        owner
            .project_device(mapping, context, permit, source.id(), &DEVICE, access, Fast)
            .unwrap()
    };
    let first = project(owner, grant);
    assert_eq!(owner.device_projection_requester(first), Ok(source.id()));
    assert_eq!(
        owner.advance_device_projection(first, Fast),
        Ok(ProjectionProgress::Active)
    );
    assert!(
        owner
            .mapping_projections(mapping)
            .unwrap()
            .eq([inline, first])
    );
    let entry = unsafe { pte.read_volatile() };
    assert_eq!((entry >> 10) << 12, start + PAGE);
    assert_eq!(entry & 15, 3);
    assert_eq!(
        owner.bind_requester(context, admin, source, 3, Fast),
        Err(nest::Error::State)
    );
    let _sweep = revoke.revoke().unwrap();
    grant.release().unwrap();
    assert_eq!(
        owner.advance_device_projection(first, Fast),
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(unsafe { pte.read_volatile() }, 0);
    unsafe {
        (ADDRESS as *mut u64).write_volatile(0xfedc);
    }
    assert_eq!(
        unsafe { ((start + PAGE) as *const u64).read_volatile() },
        0xfedc
    );
    let second = project(owner, admin);
    assert_ne!(first, second);
    assert_eq!(
        owner.advance_device_projection(first, Fast),
        Err(nest::Error::Gone)
    );
    owner
        .observe_retirement(mapping, 1, &RECEIPT, Fast)
        .unwrap();
    owner.unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(RECEIPT.observe(mapping), Ok(None));
    assert_ne!(unsafe { pte.read_volatile() }, 0);
    nest.shut_context_authorized(admin, Fast).unwrap();
    admin.release().unwrap();
    for _ in 0..32 {
        if owner.advance_context_retirement(context, Fast).unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(nest.observe_context(context), Err(nest::Error::Gone));
    RECEIPT
        .acknowledge(RECEIPT.observe(mapping).unwrap().unwrap())
        .unwrap();
    assert_eq!(owner.mapping_at(va), Ok(None));
    SOURCE.shut(cell, Fast).unwrap();
    SOURCE.release(cell).unwrap();
    let mut material = None;
    unsafe { SOURCE.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(tree.allowance.balance(), Ok(before));
    limen_server::metal::platform::boot::treaty::write(
        "PASS nest-device-projection same-mapping=1 closed-source=1 distinct-rights=1 retained-address=1 revoked=1 last-refund=1 offline=1\n",
    );
}
