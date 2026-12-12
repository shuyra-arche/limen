use crate::entry::boot::layout::prepare;
use core::alloc::Layout;
use metal::{
    memory::mmu::internal::{
        PAGE_BYTES as PAGE,
        layout::{Error, Input, Material, Pages, Processor, Stack, WIDTH},
    },
    processor::treaty::ProcessorId,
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
