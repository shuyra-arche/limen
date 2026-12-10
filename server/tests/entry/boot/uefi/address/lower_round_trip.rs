//! Real same-PE Lower switches over a confirmed K, without a second writer.
use core::{
    arch::{asm, global_asm},
    hint::black_box,
    ptr,
};
use limen_server::{
    basis::cell::table::CellPage,
    metal::{
        memory::{
            allocator::treaty::Allowance,
            mmu::{
                internal::{Usage, aarch64::context::Controls, map_leaf},
                table::{TableError, TableProgress},
                treaty::{LeafAccess, Memory},
            },
        },
        platform::boot::treaty,
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{InternalAddress, PhysicalAddress};

use super::{
    super::{
        super::{BOOT_PAGES, MARK, VALUE},
        HandoffImage, PAGE, memory, native, tables,
    },
    Plan,
};

const STACK_PAGES: usize = 16;
pub(in crate::address) const PAGES: usize = STACK_PAGES + 1;
pub(super) const STACK: usize = native::HIGH + 17 * PAGE;
pub(super) const TOP: usize = STACK + STACK_PAGES * PAGE;
// Slot zero is the exact inherited boot branch; slot one is tested for vacancy.
pub(super) const WORD: usize = (2 << 39) + MARK;
pub(super) const TARGET: u64 = !VALUE;

/// # Safety
/// The fixture exclusively owns this previously zeroed reserved RAM.
pub(in crate::address) unsafe fn initialize_marker(physical: usize) {
    let address = physical + STACK_PAGES * PAGE + MARK;
    unsafe { ptr::with_exposed_provenance_mut::<u64>(address).write(TARGET) };
}

pub(in crate::address::nest) fn map_upper_stack(
    leaf: tables::Node,
    format: native::Format,
    image: HandoffImage,
) {
    let physical = image.base + BOOT_PAGES * PAGE;
    for offset in (0..STACK_PAGES * PAGE).step_by(PAGE) {
        map(
            leaf,
            format,
            STACK + offset,
            physical + offset,
            LeafAccess::ReadWrite,
        );
    }
}

fn map(leaf: tables::Node, format: native::Format, va: usize, pa: usize, access: LeafAccess) {
    unsafe {
        map_leaf(
            leaf.store,
            leaf.id,
            format.index(InternalAddress::new(va as u64), 0).unwrap(),
            PhysicalAddress::new(pa as u64),
            access,
            Memory::Normal,
            Fast,
        )
    }
    .unwrap();
}

pub(super) fn page(
    plan: &mut Plan,
    format: native::Format,
    level: usize,
    ordinal: usize,
) -> tables::Node {
    let start = plan.window.start().get() + (ordinal * PAGE) as u64;
    unsafe {
        plan.tree.prepare_node(
            native::internal(format),
            level,
            memory::extent(start, start + PAGE as u64),
        )
    }
}

pub(super) fn marker(
    plan: &mut Plan,
    format: native::Format,
    root: tables::Node,
    start: usize,
    physical: usize,
) -> [tables::Node; 4] {
    let [leaf, second, third] =
        core::array::from_fn(|level| page(plan, format, level, start + level));
    map(leaf, format, WORD, physical, LeafAccess::ReadOnly);
    let nodes = [leaf, second, third, root];
    for level in 1..4 {
        let parent = nodes[level];
        let child = nodes[level - 1];
        parent
            .store
            .link_child(
                parent.id,
                format
                    .index(InternalAddress::new(WORD as u64), level)
                    .unwrap(),
                child.store,
                child.id,
                Fast,
            )
            .unwrap();
    }
    nodes
}

pub(super) fn map_anchor(
    plan: &mut Plan,
    format: native::Format,
    root: tables::Node,
) -> [tables::Node; 4] {
    marker(plan, format, root, 12, plan.image.base + PAGE)
}

struct RoundTrip<'a, 'control> {
    anchor: &'a mut Usage<'control, 'static, CellPage>,
    target: [tables::Node; 4],
    predecessor: Controls,
    allowance: &'static Allowance,
}

pub(super) fn check(
    plan: &mut Plan,
    anchor: &mut Usage<'_, 'static, CellPage>,
    format: native::Format,
    predecessor: Controls,
) {
    let balance = plan.tree.allowance.balance().unwrap();
    let root = page(plan, format, 3, 19);
    let target = marker(
        plan,
        format,
        root,
        16,
        plan.image.base + (BOOT_PAGES + STACK_PAGES) * PAGE,
    );
    let mut trip = RoundTrip {
        anchor,
        target,
        predecessor,
        allowance: plan.tree.allowance,
    };
    unsafe { limen_lower_witness_stack((&raw mut trip).cast(), run, TOP) };
    assert_eq!(plan.tree.allowance.balance(), Ok(balance));
    assert_eq!(unsafe { Controls::current() }, predecessor);
    treaty::write(
        "PASS Arm owned Lower round trip: actual TTBR0 K/T/K, unchanged Upper with guarded high stack, original T pages returned\n",
    );
}

extern "C" fn run(raw: *mut ()) {
    let trip = unsafe { &mut *raw.cast::<RoundTrip<'_, '_>>() };
    let frame = VALUE.rotate_left(9);
    let saved = black_box(&raw const frame);
    assert!((STACK..TOP).contains(&saved.addr()));
    let observe = || {
        let (sp, vector): (usize, u64);
        unsafe {
            asm!("mov {}, sp", "mrs {}, vbar_el1", out(reg) sp, out(reg) vector,
            options(nostack, nomem, preserves_flags))
        };
        assert!((STACK..TOP).contains(&sp));
        assert_eq!(unsafe { saved.read_volatile() }, frame);
        (unsafe { Controls::current() }, vector)
    };
    let word = ptr::with_exposed_provenance::<u64>(WORD);
    let predecessor = trip.predecessor;
    let before = observe();
    assert_eq!(before.0, predecessor);
    assert_eq!(unsafe { word.read_volatile() }, VALUE);
    unsafe { native::expect_unmapped(STACK - PAGE) };

    let root = trip.target[3];
    let physical = root.store.material(root.id).unwrap().1.start().get();
    assert_ne!(physical, predecessor.ttbr0);
    let fixed = trip.allowance.balance().unwrap();
    let mut target = unsafe {
        trip.anchor
            .prepare_lower_successor(root.store, root.id, Fast)
    }
    .expect("confirmed owned Lower lends its exact low continuity branch");
    unsafe { target.install() }.expect("native target readback");
    assert_eq!(
        observe(),
        (
            Controls {
                ttbr0: physical,
                ..predecessor
            },
            before.1
        )
    );
    assert_eq!(unsafe { word.read_volatile() }, TARGET);
    unsafe { native::expect_unmapped(STACK - PAGE) };
    assert_eq!(target.finish(Fast), Err(TableError::State));
    assert_eq!(trip.allowance.balance(), Ok(fixed));
    for node in trip.target {
        assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
    }

    unsafe { target.restore() }.expect("native K readback");
    assert_eq!(observe(), before);
    assert_eq!(unsafe { word.read_volatile() }, VALUE);
    assert!((0..24).any(|_| unsafe { target.advance_retirement(Fast) }.unwrap() == TableProgress::Complete));
    for node in trip.target {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
}

unsafe extern "C" {
    pub(super) fn limen_lower_witness_stack(trip: *mut (), run: extern "C" fn(*mut ()), top: usize);
}

global_asm!(
    ".text",
    ".p2align 2",
    ".globl limen_lower_witness_stack",
    "limen_lower_witness_stack:",
    "stp x19, x30, [sp, #-16]!",
    "mov x19, sp",
    "mov sp, x2",
    "blr x1",
    "mov sp, x19",
    "ldp x19, x30, [sp], #16",
    "ret",
);
