//! Native x86-64 predecessor → target → predecessor, on one shared high stack.
use core::{
    arch::{asm, global_asm},
    hint::black_box,
    ptr::{self, NonNull},
};
use limen_server::{
    basis::cell::table::CellPage,
    metal::{
        memory::mmu::{
            internal::{Usage, map_leaf, x86_64::context::Controls},
            table::TableProgress,
            treaty::{LeafAccess, Memory},
        },
        platform::boot::treaty,
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{InternalAddress, PhysicalAddress, PhysicalRange};

use super::{
    super::{BOOT_PAGES, MARK, ROOT_ONLY, VALUE},
    HandoffImage, PAGE, memory, native, tables,
};

const STACK_PAGES: usize = 16;
pub(in super::super) const PAGES: usize = STACK_PAGES + 1;
const GUARD: usize = native::HIGH + 16 * PAGE;
const STACK: usize = GUARD + PAGE;
const TOP: usize = STACK + STACK_PAGES * PAGE;
const TARGET_VALUE: u64 = !VALUE;

pub(in super::super) fn prepare_witness(physical: usize) {
    let marker = physical + STACK_PAGES * PAGE + MARK;
    unsafe { ptr::with_exposed_provenance_mut::<u64>(marker).write(TARGET_VALUE) };
}

pub(super) fn prepare(
    tree: &mut tables::Tree,
    format: native::Format,
    window: PhysicalRange,
    image: HandoffImage,
) {
    let start = window.start().get() + (9 * PAGE) as u64;
    let target = core::array::from_fn::<_, 4, _>(|level| {
        let physical = start + (level * PAGE) as u64;
        unsafe {
            tree.prepare_node(
                native::internal(format),
                level,
                memory::extent(physical, physical + PAGE as u64),
            )
        }
    });
    for (va, pa, access) in image.pages() {
        map(target[0], format, va, pa, access);
    }
    let physical = image.base + BOOT_PAGES * PAGE;
    map(
        target[0],
        format,
        ROOT_ONLY,
        physical + STACK_PAGES * PAGE,
        LeafAccess::ReadOnly,
    );
    prepare_stack(target[0], format, image);
    let high = InternalAddress::new(native::HIGH as u64);
    for level in 1..4 {
        let child = target[level - 1];
        let parent = target[level];
        parent
            .store
            .link_child(
                parent.id,
                format.index(high, level).unwrap(),
                child.store,
                child.id,
                Fast,
            )
            .unwrap();
    }
}

pub(super) fn prepare_stack(leaf: tables::Node, format: native::Format, image: HandoffImage) {
    let physical = image.base + BOOT_PAGES * PAGE;
    // The same RW/NX pages and a non-present bottom Guard in both roots.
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

struct Trip<'a, 'control> {
    usage: &'a mut Usage<'control, 'static, CellPage>,
    tree: &'a tables::Tree,
    original: usize,
}

pub(super) fn check(
    usage: &mut Usage<'_, 'static, CellPage>,
    tree: &tables::Tree,
    original: usize,
) {
    let mut trip = Trip {
        usage,
        tree,
        original,
    };
    // The old low call frame remains reachable through the retained boot
    // branch. The assembly trampoline borrows only the reserved high stack.
    unsafe { switch_stack((&raw mut trip).cast(), run, TOP) };
    assert_eq!(unsafe { Controls::current() }.cr3, original);
    treaty::write(
        "PASS x86 root round trip: actual CR3 K/T/K, guarded high stack and original target refund\n",
    );
}

extern "win64" fn run(trip: *mut ()) {
    let Trip {
        usage,
        tree,
        original,
    } = unsafe { &mut *trip.cast::<Trip<'_, '_>>() };
    let original = *original;
    let before = unsafe { Controls::current() };
    assert_eq!(before.cr3, original);
    let marker = ptr::with_exposed_provenance::<u64>(ROOT_ONLY + MARK);
    let frame = VALUE.rotate_left(13);
    let saved = black_box(&raw const frame);
    let rsp = || {
        let value: usize;
        unsafe { asm!("mov {}, rsp", out(reg) value, options(nomem, nostack, preserves_flags)) };
        value
    };
    assert!((STACK..TOP).contains(&rsp()));
    assert!((STACK..TOP).contains(&saved.addr()));
    assert_eq!(unsafe { marker.read_volatile() }, VALUE);
    unsafe { native::expect_unmapped(GUARD) };

    let arena = NonNull::new(ptr::with_exposed_provenance_mut(original)).unwrap();
    let [Some(unused), Some(leaf), Some(l1), Some(l2), Some(root)] = tree.spares else {
        unreachable!("one retired and four live table allocations")
    };
    let nodes = [leaf, l1, l2, root];
    assert_eq!(unused.store.locate(unused.allocation), Ok(None));
    let balance = tree.allowance.balance().unwrap().occupied().get();
    let target = root.store.material(root.id).unwrap().1.start().get() as usize;
    assert_ne!(target, original);

    // Slot zero is the original owner's immutable low splice under K, not
    // a newly inferred firmware scope. The retained K remains its predecessor.
    let mut active = unsafe { usage.prepare_shared_successor(root.store, root.id, arena, 0, Fast) }
        .expect("target borrows only the exact confirmed predecessor's slot");
    unsafe { active.install() }.expect("confirmed native target");
    let (mut active, _) = active
        .detach(Fast)
        .err()
        .expect("live target cannot detach");
    assert_eq!(
        unsafe { Controls::current() },
        Controls {
            cr3: target,
            ..before
        }
    );
    assert!((STACK..TOP).contains(&rsp()));
    assert_eq!(unsafe { marker.read_volatile() }, TARGET_VALUE);
    assert_eq!(unsafe { saved.read_volatile() }, frame);
    unsafe { native::expect_unmapped(GUARD) };
    for table in nodes.iter().chain(&tree.nodes) {
        assert_eq!(table.store.locate(table.allocation), Ok(Some(table.id)));
    }

    unsafe { active.restore() }.expect("confirmed original K");
    assert_eq!(unsafe { Controls::current() }, before);
    assert!((STACK..TOP).contains(&rsp()));
    assert_eq!(unsafe { marker.read_volatile() }, VALUE);
    assert_eq!(unsafe { saved.read_volatile() }, frame);
    assert!((0..24).any(|_| unsafe { active.advance_retirement(Fast) }.unwrap() == TableProgress::Complete));
    for node in nodes {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    for node in tree.nodes {
        assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
    }
    assert_eq!(
        tree.allowance.balance().unwrap().occupied().get(),
        balance - 4 * PAGE as u64
    );
}

unsafe extern "win64" {
    fn switch_stack(trip: *mut (), run: extern "win64" fn(*mut ()), top: usize);
}

global_asm!(
    ".text",
    ".globl switch_stack",
    "switch_stack:",
    "push r12",
    "mov r12, rsp",
    "mov rsp, r8",
    "sub rsp, 32",
    "call rdx",
    "mov rsp, r12",
    "pop r12",
    "ret",
);
