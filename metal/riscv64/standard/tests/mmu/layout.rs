//! Shared placement and real Sv39 supervisor descriptor qualification.
use core::alloc::Layout;
use metal::{
    memory::mmu::{
        LeafAccess, Memory,
        internal::{layout::*, riscv64::format::Format},
    },
    model::{InternalAddress, InternalRange},
    processor::ProcessorId,
};
use std::vec::Vec;

const HIGH: u64 = 0xffff_ffc0_0000_0000;
const Q: u64 = 4096;
fn pages(start: u64, len: u64) -> Pages {
    Pages::new(start, u128::from(start) + u128::from(len)).unwrap()
}
fn cpu(id: usize, pa: u64) -> Processor<'static> {
    let stack = |offset: u64| Stack {
        physical: pa + offset * Q,
        alignment: 16,
        tail: Layout::new::<()>(),
    };
    Processor {
        id: ProcessorId::new(id),
        header: Material {
            layout: Layout::new::<usize>(),
            physical: pa,
            guard: false,
        },
        minor: stack(1),
        trap: Stack {
            tail: Layout::new::<usize>(),
            ..stack(17)
        },
        panic: stack(22),
        native: &[],
    }
}
fn input<'a>(processors: &'a [Processor<'a>]) -> Input<'a> {
    Input {
        private: pages(0, 1 << 38),
        shared: pages(HIGH, 1 << 38),
        reserved: &[],
        fixed: &[],
        ram: &[],
        devices: &[],
        dynamic: 0,
        boundary: Q,
        major: ProcessorId::new(77),
        processors,
    }
}

#[test]
fn gaps_are_never_backfilled_and_device_alignment_is_absolute() {
    let cpus = [cpu(77, 0x100000), cpu(0x12345, 0x200000)];
    let ram = [pages(Q, Q)];
    let devices = [Device {
        physical: pages(3 * Q, Q),
        alignment: 65536,
    }];
    let plan = Plan::new(Input {
        ram: &ram,
        devices: &devices,
        dynamic: Q,
        ..input(&cpus)
    })
    .unwrap();
    assert_eq!(plan.direct(), Some(pages(HIGH, Q)));
    assert_eq!(plan.devices(), Some(pages(HIGH + 16 * Q, Q)));
    assert_eq!(plan.dynamic(), Some(pages(HIGH + 17 * Q, Q)));
    assert_eq!(plan.slot(cpus[0].id), Some(HIGH + WIDTH));
    assert_eq!(plan.slot(cpus[1].id), Some(HIGH + 2 * WIDTH));
    assert_eq!(plan.slot(ProcessorId::new(0)), None);
    // The baseline Sv39 encoder cannot claim device attributes.
    let mut calls = 0;
    assert_eq!(
        plan.populate(super::format::internal(Format::Sv39), |_, _, _, _| {
            calls += 1;
            Ok::<_, ()>(())
        }),
        Err(BuildError::Plan(Error::Descriptor))
    );
    assert_eq!(calls, 0);
}

#[test]
fn page_emission_keeps_guards_holes_and_dynamic_vacant() {
    let cpus = [cpu(77, 0x100000)];
    let ram = [pages(Q, Q), pages(3 * Q, Q)];
    let plan = Plan::new(Input {
        ram: &ram,
        dynamic: Q,
        ..input(&cpus)
    })
    .unwrap();
    use metal::model::{ByteLength, PhysicalAddress};
    let range = |bytes| {
        PhysicalAddress::new(Q)
            .range(ByteLength::new(bytes))
            .unwrap()
    };
    assert_eq!(plan.direct_range(range(Q)), Some(HIGH));
    assert_eq!(plan.direct_range(range(3 * Q)), None);
    assert_eq!(plan.direct_address(2 * Q), None);
    assert_eq!(plan.direct_address(3 * Q + 45), Some(HIGH + 2 * Q + 45));
    let mut mapped = Vec::new();
    let format = super::format::internal(Format::Sv39);
    plan.populate(format, |address, physical, access, memory| {
        assert_eq!((access, memory), (LeafAccess::ReadWrite, Memory::Normal));
        mapped.push((address.get(), physical.get()));
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(mapped.len(), 2 + 1 + 16 + 5 + 4);
    assert_eq!(&mapped[..2], &[(HIGH, Q), (HIGH + 2 * Q, 3 * Q)]);
    let mut parts = Vec::new();
    plan.positions(cpus[0].id, |p| parts.push(p)).unwrap();
    assert_eq!(parts[2].mapped.end(), parts[2].end + Q as u128);
    for part in &parts[1..] {
        assert!(!mapped.iter().any(|p| p.0 == part.guard.unwrap().start()));
        assert!(mapped.contains(&(part.start, part.physical)));
    }
    let mut calls = 0;
    assert_eq!(
        plan.populate(format, |_, _, _, _| {
            calls += 1;
            if calls == 3 { Err(42) } else { Ok(()) }
        }),
        Err(BuildError::Table(42))
    );
    assert_eq!(calls, 3);
}

#[test]
fn fixed_trampoline_and_inherited_empty_entries_stay_reserved() {
    let cpus = [cpu(77, 0x100000)];
    let fixed = [Mapping {
        virtual_pages: pages(8 * Q, 2 * Q),
        physical: 0x50000,
        access: LeafAccess::ReadExecute,
        memory: Memory::Normal,
    }];
    let reserved = [pages(8 * Q, 8 * Q), pages(HIGH + Q, Q)];
    let spec = Input {
        fixed: &fixed,
        reserved: &reserved,
        ..input(&cpus)
    };
    let plan = Plan::new(spec).unwrap();
    assert_eq!(plan.slots().start(), HIGH + WIDTH);
    let range = |n: u64| {
        InternalRange::new(
            InternalAddress::new(n * Q),
            InternalAddress::new((n + 1) * Q),
        )
        .unwrap()
    };
    assert_eq!(plan.conflict(range(0)), Some(Q as u128));
    assert_eq!(plan.conflict(range(15)), Some(16 * Q as u128));
    assert_eq!(plan.conflict(range(16)), None);
    plan.continuity(&fixed).unwrap();
    assert_eq!(
        plan.continuity(&[Mapping {
            physical: 0,
            ..fixed[0]
        }]),
        Err(Error::Continuity)
    );
    assert_eq!(
        Plan::new(Input {
            ram: &[pages(0x50000, Q)],
            ..spec
        })
        .unwrap_err(),
        Error::Overlap
    );
}

#[test]
fn top_endpoint_capacity_and_duplicate_id_are_checked() {
    let cpus = [cpu(77, 0x100000)];
    let high = pages(0u64.wrapping_sub(WIDTH), WIDTH);
    let plan = Plan::new(Input {
        shared: high,
        ..input(&cpus)
    })
    .unwrap();
    assert_eq!(plan.slots().end(), 1u128 << 64);
    assert_eq!(
        Plan::new(Input {
            shared: high,
            dynamic: Q,
            ..input(&cpus)
        })
        .unwrap_err(),
        Error::Capacity
    );
    assert_eq!(
        Plan::new(input(&[cpus[0], cpu(77, 0x200000)])).unwrap_err(),
        Error::Identity
    );
    let huge = Material {
        layout: Layout::from_size_align(WIDTH as usize, 16).unwrap(),
        physical: 0x800000,
        guard: true,
    };
    assert_eq!(
        Plan::new(input(&[Processor {
            native: &[huge],
            ..cpus[0]
        }]))
        .unwrap_err(),
        Error::Capacity
    );
    let bad = Stack {
        alignment: Q * 3,
        ..cpus[0].minor
    };
    assert_eq!(
        Plan::new(input(&[Processor {
            minor: bad,
            ..cpus[0]
        }]))
        .unwrap_err(),
        Error::Alignment
    );
}

#[test]
fn budget_uses_complete_prefixes_skipping_holes_and_unused_guards() {
    let cpus = [cpu(77, 0x100000)];
    let ram = [
        pages((1 << 30) + Q, Q),
        pages(0, Q),
        pages((1 << 21) - Q, 2 * Q),
    ];
    let plan = Plan::new(Input {
        ram: &ram,
        dynamic: 1 << 30,
        ..input(&cpus)
    })
    .unwrap();
    let format = super::format::internal(Format::Sv39);
    let budget = plan.budget(format).unwrap();
    // The final Slot occupies a third GiB. The first Direct segment
    // crosses a 2 MiB boundary even though the input is not sorted.
    assert_eq!(budget.levels(), &[4, 3, 1]);
    assert_eq!(budget.nodes(), 8);
    assert_eq!(budget.edges(), 7);
    let mut leaves = 0;
    plan.populate(format, |_, _, _, _| {
        leaves += 1;
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(budget.leaves(), leaves);
    let path = Path::new(format, InternalAddress::new(HIGH + (1 << 30) + Q)).unwrap();
    assert_eq!(path.indices(), &[1, 0, 257]);
    assert_eq!(path.base(0), Some(HIGH + (1 << 30)));
    assert_eq!(path.base(2), Some(0));
    assert_eq!(path.base(3), None);
}
