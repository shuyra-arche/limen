use crate::entry::boot::layout::prepare;
use core::alloc::Layout;
use metal::{
    memory::mmu::internal::{
        PAGE_BYTES as PAGE,
        layout::{Error, Input, Material, Pages, Processor, Stack, WIDTH},
    },
    processor::treaty::{ProcessorId, stack},
};

fn pages(start: u64, bytes: u64) -> Pages {
    Pages::new(start, u128::from(start + bytes)).unwrap()
}

#[test]
fn permanent_arenas_must_fit_before_direct_and_slots_are_placed() {
    let stack = |index: u64| Stack {
        physical: (256 + index) * PAGE,
        alignment: PAGE,
        tail: Layout::new::<()>(),
    };
    let major = ProcessorId::new(3);
    let cpu = Processor {
        id: major,
        header: Material {
            physical: 256 * PAGE,
            layout: Layout::new::<usize>(),
            guard: false,
        },
        minor: stack(1),
        trap: stack(17),
        panic: stack(22),
        native: &[],
    };
    let arena = pages(WIDTH, WIDTH);
    let ram = [pages(0, PAGE), pages(4 * PAGE, PAGE)];
    let input = Input {
        private: pages(0, WIDTH),
        shared: pages(WIDTH, 3 * WIDTH),
        reserved: &[arena],
        fixed: &[],
        ram: &ram,
        devices: &[],
        dynamic: 0,
        boundary: PAGE,
        major,
        processors: &[cpu],
    };
    let immutable = [pages(PAGE, 2 * PAGE)];
    let plan = prepare(input, &[arena], &immutable).unwrap();
    assert_eq!(plan.direct_address(0), Some(2 * WIDTH));
    assert_eq!(plan.direct_address(PAGE), None);
    assert_eq!(plan.slot(major), Some(3 * WIDTH));
    // Even an unmapped Shared hole is unavailable to native bridge pages.
    let mut tree = crate::entry::boot::Tree::<8>::new(metal_riscv64::mmu::format::internal(
        metal::memory::mmu::internal::riscv64::format::Format::Sv39,
    ));
    let alias = metal::memory::mmu::internal::layout::Mapping {
        virtual_pages: pages(2 * WIDTH + PAGE, PAGE),
        physical: 8 * PAGE,
        access: metal::memory::mmu::treaty::LeafAccess::ReadOnly,
        memory: metal::memory::mmu::treaty::Memory::Normal,
    };
    assert!(matches!(
        tree.reserve_kernel(Some((&plan, immutable[0])), &[], &[alias]),
        Err(metal::memory::mmu::table::TableError::Occupied)
    ));
    // Outside Shared, the same bridge must not alias protected backing.
    let bridge = metal::memory::mmu::internal::layout::Mapping {
        virtual_pages: pages(6 * WIDTH, PAGE),
        physical: PAGE,
        ..alias
    };
    assert!(matches!(
        tree.reserve_kernel(Some((&plan, immutable[0])), &[], &[bridge]),
        Err(metal::memory::mmu::table::TableError::Occupied)
    ));
    assert_eq!(tree.count(), 0);
    let allowed = metal::memory::mmu::internal::layout::Mapping {
        physical: 8 * PAGE,
        ..bridge
    };
    let guarded = Some((&plan, immutable[0]));
    assert!(matches!(
        tree.reserve_kernel(
            guarded,
            &[metal::model::InternalAddress::new(2 * WIDTH)],
            &[]
        ),
        Err(metal::memory::mmu::table::TableError::Occupied)
    ));
    let writable = metal::memory::mmu::internal::layout::Mapping {
        virtual_pages: pages(7 * WIDTH, PAGE),
        access: metal::memory::mmu::treaty::LeafAccess::ReadWrite,
        ..allowed
    };
    assert!(matches!(
        tree.reserve_kernel(guarded, &[], &[allowed, writable]),
        Err(metal::memory::mmu::table::TableError::Occupied)
    ));
    assert_eq!(tree.count(), 0);
    tree.reserve_kernel(guarded, &[], &[allowed]).unwrap();
    assert!(tree.count() > 0);
    assert_eq!(
        prepare(input, &[pages(WIDTH, WIDTH + PAGE)], &immutable).unwrap_err(),
        Error::Capacity
    );
    assert_eq!(
        prepare(
            Input {
                shared: pages(WIDTH, 3 * WIDTH - PAGE),
                ..input
            },
            &[arena],
            &immutable
        )
        .unwrap_err(),
        Error::Capacity
    );
    // The last page alone overlaps the second sparse Direct segment.
    assert_eq!(
        prepare(input, &[arena], &[pages(PAGE, 4 * PAGE)]).unwrap_err(),
        Error::Overlap
    );
    assert_eq!(
        prepare(input, &[arena], &[pages(257 * PAGE, PAGE)]).unwrap_err(),
        Error::Overlap
    );
}

#[test]
fn sparse_hardware_ids_use_compact_slots_and_reject_duplicates() {
    let mut cpus = [99, 0, usize::MAX - 1, 17].map(|id| Processor {
        id: ProcessorId::new(id),
        header: Material {
            physical: 0,
            layout: Layout::new::<usize>(),
            guard: false,
        },
        minor: Stack {
            physical: 0,
            alignment: PAGE,
            tail: Layout::new::<()>(),
        },
        trap: Stack {
            physical: 0,
            alignment: PAGE,
            tail: Layout::new::<()>(),
        },
        panic: Stack {
            physical: 0,
            alignment: PAGE,
            tail: Layout::new::<()>(),
        },
        native: &[],
    });
    for (i, cpu) in cpus.iter_mut().enumerate() {
        let base = (i as u64 + 16) * WIDTH;
        cpu.header.physical = base;
        cpu.minor.physical = base + PAGE;
        cpu.trap.physical = base + 17 * PAGE;
        cpu.panic.physical = base + 22 * PAGE;
    }
    let input = Input {
        private: pages(0, WIDTH),
        shared: pages(WIDTH, 4 * WIDTH),
        reserved: &[],
        fixed: &[],
        ram: &[],
        devices: &[],
        dynamic: 0,
        boundary: PAGE,
        major: cpus[0].id,
        processors: &cpus,
    };
    let plan = prepare(input, &[], &[]).unwrap();
    for (i, cpu) in cpus.iter().enumerate() {
        assert_eq!(plan.slot(cpu.id), Some((i as u64 + 1) * WIDTH));
        // Slot zero and launched peers have the same resident stack budget.
        let mut dispatcher = None;
        plan.positions(cpu.id, |part| {
            if part.physical == cpu.minor.physical {
                dispatcher = Some(part);
            }
        })
        .unwrap();
        let dispatcher = dispatcher.unwrap();
        assert_eq!(
            dispatcher.end - u128::from(dispatcher.start),
            stack::DISPATCHER as u128
        );
        assert_eq!(dispatcher.guard.unwrap().bytes(), u128::from(PAGE));
    }
    let mut bad = cpus;
    bad[3].id = cpus[0].id;
    assert_eq!(
        prepare(
            Input {
                processors: &bad,
                ..input
            },
            &[],
            &[]
        )
        .unwrap_err(),
        Error::Identity
    );
}

#[test]
fn charge_distinct_native_table_prefixes_and_skip_holes() {
    use crate::entry::boot::Tree;
    use metal::memory::mmu::{internal::riscv64::format::Format, treaty::LeafAccess::*};
    let leaves = [
        (1 << 30, 0x9000, ReadWrite),
        (0x1ff000, 0x1000, ReadExecute),
        (0x200000, 0x2000, ReadOnly),
        (0x201000, 0x3000, ReadOnly),
    ];
    for mode in [Format::Sv39, Format::Sv48, Format::Sv57] {
        let mut tree = Tree::<8>::new(metal_riscv64::mmu::format::internal(mode));
        if mode == Format::Sv39 {
            tree.reserve_user(&leaves).unwrap();
        } else {
            // These modes supply supervisor geometry only. Their native
            // encoders must still reject an unsupported User descriptor.
            assert!(matches!(
                tree.reserve_user(&leaves),
                Err(metal::memory::mmu::table::TableError::Layout)
            ));
            assert_eq!(tree.count(), 0);
            for &(address, _, _) in &leaves {
                tree.reserve(metal::model::InternalAddress::new(address as u64))
                    .unwrap();
            }
        }
        // Three leaf tables, two level-one tables and one shared chain.
        assert_eq!(tree.count(), mode.levels() + 3);
        assert_eq!(tree.nodes().count(), 0);
    }
}

#[test]
fn user_preflight_preserves_original_directory_on_capacity_and_address_refusals() {
    use crate::entry::boot::Tree;
    use metal::memory::mmu::{
        internal::riscv64::format::Format, table::TableError, treaty::LeafAccess::ReadOnly,
    };
    let format = metal_riscv64::mmu::format::internal(Format::Sv39);
    let mut tree = Tree::<3>::new(format);
    let first = (0x1ff000, 0x9000, ReadOnly);
    let second = (0x200000, 0x8000, ReadOnly);
    assert!(matches!(
        tree.reserve_user(&[first, second]),
        Err(TableError::Exhausted)
    ));
    assert!(matches!(
        tree.reserve_user(&[first, first]),
        Err(TableError::Occupied)
    ));
    for invalid in [
        (0x200001, 0x8000, ReadOnly),
        (0x200000, 0x8001, ReadOnly),
        (1 << 38, 0x8000, ReadOnly),
    ] {
        assert!(matches!(
            tree.reserve_user(&[first, invalid]),
            Err(TableError::Layout)
        ));
        assert_eq!(tree.count(), 0);
    }
    tree.reserve_user(&[second]).unwrap();
    assert_eq!(tree.count(), 3);
    assert!(tree.reserve_user(&[first]).is_err());
    assert_eq!(tree.count(), 3);
}

#[test]
fn preflight_the_whole_kernel_bridge_before_spending() {
    use crate::entry::boot::Tree;
    use metal::memory::mmu::{
        internal::{layout::Mapping, riscv64::format::Format},
        table::TableError,
        treaty::{LeafAccess, Memory},
    };
    let format = metal_riscv64::mmu::format::internal(Format::Sv39);
    let mut tree = Tree::<4>::new(format);
    let bridge = Mapping {
        virtual_pages: pages(0x1ff000, 2 * PAGE),
        physical: PAGE,
        access: LeafAccess::ReadExecute,
        memory: Memory::Normal,
    };
    assert!(matches!(
        tree.reserve_kernel(None, &[], &[bridge, bridge]),
        Err(TableError::Occupied)
    ));
    let invalid = Mapping {
        physical: u64::MAX - PAGE + 1,
        ..bridge
    };
    assert!(matches!(
        tree.reserve_kernel(None, &[], &[invalid]),
        Err(TableError::Layout)
    ));
    assert_eq!(tree.count(), 0);
    assert!(matches!(
        Tree::<3>::new(format).reserve_kernel(None, &[], &[bridge]),
        Err(TableError::Exhausted)
    ));
    tree.reserve_kernel(None, &[], &[bridge]).unwrap();
    assert_eq!(tree.count(), 4);
    assert_eq!(tree.nodes().count(), 0);
}
