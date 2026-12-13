//! The owned successor uses original allocator allocations, never raw PPNs as material.
use super::{PAGE, extent, mapped, retirement};

use guest::Boot;
use metal::memory::mmu::internal::layout::{Mapping, Path};
use metal::model::{ByteLength, InternalAddress, PhysicalAddress, PhysicalRange};
use metal_riscv64::mmu::format::Descriptors;
use {
    limen_server::{
        basis::{cell::table::CellPage, pend::initial::Handle},
        entry::boot::{Condition, Retirement},
        utils::{
            allocator::treaty::{Allocator, Allowance, RegionDescription},
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::memory::mmu::{
        internal::{OwnedTable, QualifiedRoot, riscv64::format::Format},
        table::{TableId, TableProgress},
    },
};

pub(super) const FORMAT: Format = Format::Sv39;
const BASE: u64 = 0x8460_0000;
pub(super) const NODES: usize = 22;
const ROOT_PAGES: u64 = 12;
const PAGES: u64 = ROOT_PAGES + NODES as u64 + 1;
type Store = OwnedTable<CellPage>;
use super::boot::{Arena, Capacity, Reclaimed, TableStorage, Tables, Tree};
static mut ARENA: Arena = Arena::new();
static mut SLOTS: [TableStorage<NODES>; NODES + 1] = [const { TableStorage::new() }; NODES + 1];

pub(super) fn range() -> PhysicalRange {
    extent(BASE, BASE + PAGES * PAGE)
}

pub(super) struct Trees {
    pub(super) allowance: &'static Allowance,
    pages: Tables<NODES>,
    directory: Tree<NODES>,
    prepaid: u64,
}

pub(super) fn memory(
    boot: &Boot<'_>,
    scope: PhysicalRange,
    delayed: [RegionDescription; 2],
) -> super::boot::Memory<NODES> {
    static mut DELAYED: core::mem::MaybeUninit<[RegionDescription; 2]> =
        core::mem::MaybeUninit::uninit();
    static mut REGIONS: [Option<RegionDescription>; 1] = [None];
    let metadata = extent(BASE, BASE + ROOT_PAGES * PAGE);
    super::boot::Memory {
        early: retirement(boot, scope),
        delayed: unsafe { (&mut *(&raw mut DELAYED)).write(delayed) },
        regions: unsafe { &mut *(&raw mut REGIONS) },
        metadata,
        tables: extent(metadata.end().get(), range().end().get()),
        decks: extent(super::EDGES, super::DECKS),
        cells: extent(super::DECKS + 2 * PAGE, super::DECKS + 4 * PAGE),
        capacity: Capacity {
            roots: 24,
            allocations: NODES + 10,
            edits: 256,
            bytes: scope.length().get() - ROOT_PAGES * PAGE,
        },
        slots: unsafe { &mut *(&raw mut SLOTS) },
        mapped,
        close: &super::CLOSE,
    }
}

impl Trees {
    pub(super) fn qualify(
        boot: &Boot<'_>,
        delayed: &[RegionDescription],
        scope: PhysicalRange,
    ) -> Self {
        let evidence = retirement(boot, scope);
        let mut descriptions = [None];
        let mut regions = boot
            .regions(ByteLength::new(PAGE), Some(&evidence), &mut descriptions)
            .unwrap();
        assert!(regions.entries().map(|region| region.physical).eq([scope]));
        let pages = scope.length().get() / PAGE;
        let backing = extent(BASE, BASE + ROOT_PAGES * PAGE);
        let pages = unsafe {
            (&mut *(&raw mut ARENA)).establish(
                &mut regions,
                delayed,
                backing,
                extent(backing.end().get(), range().end().get()),
                Capacity {
                    roots: 24,
                    allocations: NODES + 10,
                    edits: 256,
                    bytes: (pages - ROOT_PAGES) * PAGE,
                },
                &mut *(&raw mut SLOTS),
                mapped,
            )
        }
        .unwrap();
        Self::from_pages(pages)
    }
    pub(super) fn from_pages(pages: Tables<NODES>) -> Self {
        Self {
            allowance: pages.allowance,
            pages,
            prepaid: 0,
            directory: Tree::new(metal_riscv64::mmu::format::internal(FORMAT)),
        }
    }

    pub(super) fn account_material(&mut self) {
        assert_eq!(self.pages.used(), 0);
        self.prepaid = self.allowance.balance().unwrap().occupied().get();
    }

    fn check_unused(&mut self) {
        let before = self.allowance.balance().unwrap();
        let (store, id) = self
            .pages
            .issue(metal_riscv64::mmu::format::internal(FORMAT), 2)
            .ok()
            .unwrap();
        assert_eq!(
            self.allowance.balance().unwrap().occupied().get(),
            before.occupied().get() + PAGE
        );
        let frozen = unsafe { QualifiedRoot::prepare(store, id, Fast) }.unwrap();
        let mut retirement = frozen.begin_retirement(Fast).ok().unwrap();
        loop {
            if retirement.advance(Fast).unwrap() == TableProgress::Complete {
                break;
            }
        }
        assert_eq!(self.allowance.balance(), Ok(before));
    }

    #[inline(never)]
    pub(super) fn finish(mut self, bridge: &[Mapping]) -> Owner {
        let later = if crate::DISPATCHER_HANDOFF {
            10
        } else if crate::PRIVATE_STACK_HANDOFF {
            2
        } else {
            0
        };
        let shared = crate::DISPATCHER_HANDOFF.then(super::production::runtime::plan);
        self.check_unused();
        unsafe {
            self.pages
                .kernel(&mut self.directory, shared, &[], bridge, later)
        }
        .ok()
        .unwrap();
        for segment in bridge {
            for offset in (0..segment.virtual_pages.bytes() as u64).step_by(PAGE as usize) {
                let address = InternalAddress::new(segment.virtual_pages.start() + offset);
                let physical = PhysicalAddress::new(segment.physical + offset);
                assert_eq!(
                    self.directory.read_private(address).unwrap(),
                    FORMAT.leaf(physical, 0, segment.access).unwrap()
                );
            }
        }
        use metal::memory::mmu::{internal::layout::link, table::TableError};
        let format = metal_riscv64::mmu::format::internal(FORMAT);
        let nodes = self.directory.nodes();
        // Reject a missing parent and a duplicate generation before linking
        // any edge. The original pages must still form the complete tree.
        let missing = nodes
            .clone()
            .enumerate()
            .filter_map(|(i, node)| (i != 1).then_some(node));
        assert!(matches!(
            link(format, missing, Fast),
            Err(TableError::Layout)
        ));
        let duplicate = nodes.clone().chain(nodes.clone().take(1));
        assert!(matches!(
            link(format, duplicate, Fast),
            Err(TableError::Occupied)
        ));
        let (root, id) = self.directory.finish().unwrap();
        let physical = root.material(id).unwrap().1.start();
        let retained = unsafe { QualifiedRoot::prepare(root, id, Fast) }.unwrap();
        let charged = self.prepaid + self.directory.count() as u64 * PAGE;
        assert_eq!(self.allowance.balance().unwrap().occupied().get(), charged);
        Owner {
            retained: Some(retained),
            physical,
            charged,
            allowance: self.allowance,
            pages: self.pages,
        }
    }
}

pub(super) struct Owner {
    pub(super) retained: Option<QualifiedRoot<CellPage>>,
    pub(super) physical: PhysicalAddress,
    pub(super) charged: u64,
    pub(super) allowance: &'static Allowance,
    pub(super) pages: Tables<NODES>,
}

pub(super) struct BootTables {
    source: &'static Allocator,
    handle: Handle,
    slot: &'static mut TableStorage<NODES>,
    description: RegionDescription,
}

impl BootTables {
    /// The original major is on the permanent stack; the minor has yet to
    /// start. The early root's pages are independent of the image and DTB.
    pub(super) fn retire(self, custody: &mut super::private_stack::ResidentCustody) {
        use limen_server::{basis::nest, utils::allocator::treaty::Error};
        use metal::memory::mmu::treaty::SwitchError;

        let Self {
            source,
            handle,
            slot,
            description,
        } = self;
        let physical = description.physical;
        assert!(
            source
                .regions()
                .all(|(_, region)| !region.physical.overlaps(physical))
        );
        let mut evidence = Retirement::new(physical);
        // Native entry consumed the original borrow of the supply. The
        // permanent dispatcher owns the remaining predecessor obligation.
        unsafe {
            evidence.record(Condition::NoEarlyBorrow);
            assert!(matches!(
                evidence.grant(source, description),
                Err(Error::Range)
            ));
            assert!(matches!(
                custody.retire_boot_predecessor(physical.end()),
                Err(nest::Error::Switch(SwitchError::Scope))
            ));
            custody.retire_boot_predecessor(physical.start()).unwrap();
            assert!(matches!(
                custody.retire_boot_predecessor(physical.start()),
                Err(nest::Error::Switch(SwitchError::Scope))
            ));
            evidence.record(Condition::TranslationRetired);
            assert!(matches!(
                evidence.grant(source, description),
                Err(Error::Range)
            ));
            // The virt fixture never gives this private extent to a device.
            evidence.record(Condition::DevicesIsolated);
        }
        let mut grant = unsafe { evidence.grant(source, description) }.unwrap();
        let region = grant.admit(Fast).unwrap();
        assert_eq!(grant.admit(Fast), Ok(region));
        assert!(
            source
                .regions()
                .filter(|(_, value)| value.physical.overlaps(physical))
                .eq([(region, description)])
        );

        let old_root = extent(physical.start().get(), physical.start().get() + PAGE);
        let (table, id) = unsafe {
            slot.issue(
                handle,
                metal_riscv64::mmu::format::internal(FORMAT),
                2,
                old_root,
                mapped,
            )
        }
        .ok()
        .unwrap();
        assert_eq!(table.material(id).unwrap().1, old_root);
        // Prove the original physical root now belongs to a fresh owner.
        let _retained = unsafe { QualifiedRoot::prepare(table, id, Fast) }.unwrap();
    }
}

impl Owner {
    pub(super) fn table_pages(&self) -> usize {
        self.pages.used() - 1
    }
    pub(super) fn boot_tables(&self, description: RegionDescription) -> BootTables {
        static mut RECYCLE: Reclaimed<NODES> = Reclaimed::new();
        let (handle, slot) =
            unsafe { (&mut *(&raw mut RECYCLE)).reserve(self.allowance, description.physical) }
                .unwrap();
        BootTables {
            source: self.allowance.source(),
            handle,
            slot,
            description,
        }
    }

    /// Prepare one still-private branch and its leaf table from the original
    /// allocator. The caller publishes the whole branch through Custody.
    pub(super) fn prepare_path(
        &mut self,
        address: InternalAddress,
    ) -> ((&'static Store, TableId), PhysicalAddress) {
        let format = metal_riscv64::mmu::format::internal(FORMAT);
        let path = Path::new(format, address).unwrap();
        assert!(self.pages.remaining() >= 2);
        let middle = self.pages.issue(format, 1).ok().unwrap();
        let leaf = self.pages.issue(format, 0).ok().unwrap();
        middle
            .0
            .link_child(middle.1, path.indices()[1], leaf.0, leaf.1, Fast)
            .unwrap();
        (middle, leaf.0.material(leaf.1).unwrap().1.start())
    }
}
