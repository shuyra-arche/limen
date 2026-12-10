//! Two owned Sv39 roots over the same resident dispatcher's live stack.

use super::*;
use core::ops::Range;
use limen_server::metal::{
    memory::mmu::{table::TableProgress, treaty::SwitchError},
    platform::description::treaty::devicetree::DeviceTree,
    processor::treaty::RiscvCpus,
    sync::treaty::TurnLock,
};

#[path = "../../../../../processor/execution/runtime_terminal/fault.rs"]
mod fault;

use limen_server::{
    entry::hook::Binding as Hook,
    metal::processor::treaty::{RuntimeTrap, Sources},
};

static HOOK: Hook<()> = Hook::new((), |_, _| panic!("unexpected interrupt"));
static LOCAL: RuntimeTrap = RuntimeTrap::with_panic(
    HOOK.entry(),
    Sources::Software,
    &fault::limen_runtime_terminal_panic,
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ordinary,
    Same,
    Other,
}

fn mode(boot: &Boot<'_>) -> Mode {
    let tree = boot.device_tree_description().unwrap();
    let mut nodes = tree.nodes();
    let root = nodes.next().unwrap().id();
    let mut chosen =
        nodes.filter(|node| node.parent_id() == Some(root) && node.name() == b"chosen");
    let args = chosen
        .next()
        .and_then(|node| node.property(b"bootargs").unwrap());
    assert!(chosen.next().is_none());
    match args {
        None | Some(b"\0") => Mode::Ordinary,
        Some(b"limen.root-round-trip=same\0") => Mode::Same,
        Some(b"limen.root-round-trip=other\0") => Mode::Other,
        _ => panic!("unexpected root-round-trip bootargs"),
    }
}

struct Roots {
    mode: Mode,
    kernel: QualifiedRoot<CellPage>,
    target: QualifiedRoot<CellPage>,
    kernel_physical: PhysicalAddress,
    target_physical: PhysicalAddress,
    firmware: Range<usize>,
}

static ORIGINAL: TurnLock<Option<Roots>> = TurnLock::new(None);

pub(super) fn check(boot: &mut Boot<'_>) {
    smp::start::<true>(boot);
    let range = extent(BASE, BASE + PAGES as u64 * PAGE);
    let evidence = retirement(boot, range);
    let mut description = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut description)
        .unwrap();
    let mut allowance = None;
    let source = unsafe {
        regions.allocator(
            &mut Some(mapped(extent(BASE, BASE + BACKING as u64 * PAGE))),
            Config {
                granule: ByteLength::new(PAGE),
                maximum: range.length(),
                regions: 1,
                grains: PAGES,
                roots: 8,
                allocations: ALLOCATION_CAPACITY,
                returns: ALLOCATION_CAPACITY,
                allowances: 1,
                edits: 128,
            },
            ALLOCATION_CAPACITY as u64 * PAGE,
            &mut allowance,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    let allowance = allowance.as_ref().unwrap();
    assert!(ptr::eq(source, allowance.source()));
    let mut spending = None;
    let mut closing = None;
    unsafe {
        SPENDING.publish_initial(
            allowance,
            ByteLength::new(PAGE),
            Alignment::new(PAGE).unwrap(),
            Initial {
                spending: &mut spending,
                closing: &mut closing,
            },
            Fast,
        )
    }
    .unwrap();
    let handle = spending.unwrap();
    let initial = allowance.balance().unwrap();
    let build = |first_slot, witness| {
        let mut tree = Tree {
            first_slot,
            allowance,
            handle,
            nodes: [None; CAPACITY],
            count: 0,
        };
        let node = prepare_working_tree(&mut tree, boot, range, None, witness);
        let root = unsafe { QualifiedRoot::prepare(node.store, node.id, Fast) }.unwrap();
        (tree, node, root)
    };
    let (kernel_tree, kernel, original) = build(0, &WITNESS);
    let (target_tree, target, next) = build(CAPACITY, &REPLACEMENT);
    assert_eq!(
        allowance.balance().unwrap().occupied().get(),
        (kernel_tree.count + target_tree.count) as u64 * PAGE
    );
    let start = Roots {
        mode: mode(boot),
        kernel: original,
        target: next,
        kernel_physical: kernel.store.material(kernel.id).unwrap().1.start(),
        target_physical: target.store.material(target.id).unwrap().1.start(),
        firmware: boot.device_tree().unwrap(),
    };
    assert_ne!(start.kernel_physical, start.target_physical);
    ORIGINAL
        .acquire(|slot| assert!(slot.replace(start).is_none()))
        .unwrap();
    smp::run_root_round_trip();
    let restored = ORIGINAL.acquire(|slot| slot.take().unwrap()).unwrap();
    assert_eq!(restored.kernel.id(), kernel.id);
    assert_eq!(restored.target.id(), target.id);
    assert_eq!(Context::current(), Some(Context::BARE));
    for (root, tree) in [
        (restored.target, &target_tree),
        (restored.kernel, &kernel_tree),
    ] {
        let mut retirement = root.begin_retirement(Fast).ok().unwrap();
        assert!(
            (0..8 * CAPACITY).any(|_| retirement.advance(Fast).unwrap() == TableProgress::Complete)
        );
        for node in tree.nodes.iter().flatten() {
            assert_eq!(node.store.locate(node.allocation), Ok(None));
        }
    }
    assert_eq!(allowance.balance(), Ok(initial));
    limen_server::metal::platform::boot::treaty::write(
        "PASS owned root round-trip: resident stack, exact predecessor, distinct leaves and both refunds\n",
    );
}

#[inline(never)]
pub(super) fn on_resident_stack(stack: Range<usize>) {
    let mut roots = ORIGINAL.acquire(|slot| slot.take().unwrap()).unwrap();
    let bytes = unsafe {
        core::slice::from_raw_parts(roots.firmware.start as *const u8, roots.firmware.len())
    };
    let description = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&description).unwrap().unwrap();
    let cpu = cpus.cpu(smp::peer() as u64).unwrap();
    let mmu = RiscvMmu::describe(&cpu).unwrap().unwrap();
    let mut control = unsafe { admit_context(mmu) }.unwrap();
    let mut kernel = unsafe { roots.kernel.bind(&mut control, Fast) }
        .ok()
        .unwrap();
    let target = match unsafe { roots.target.bind_over(&mut kernel, Fast) } {
        Err((target, error)) => {
            assert!(matches!(
                error,
                limen_server::metal::memory::mmu::internal::LocalTableError::Switch(
                    SwitchError::Current
                )
            ));
            target
        }
        Ok(_) => panic!("unconfirmed predecessor lent its control"),
    };
    assert_eq!(Context::current(), Some(Context::BARE));
    unsafe { kernel.install() }.unwrap();
    observe(&stack, roots.kernel_physical, WITNESS.0[0]);
    if roots.mode != Mode::Ordinary {
        let panic = fault::limen_runtime_terminal_panic.range();
        assert!(panic.end <= stack.start || stack.end <= panic.start);
        unsafe { LOCAL.install() }.unwrap();
        if roots.mode == Mode::Same {
            limen_server::metal::platform::boot::treaty::write(
                "OBS runtime-terminal owned: installation root\n",
            );
            unsafe { fault::invalid_stack() }
        }
    }
    {
        let mut installed = unsafe { target.bind_over(&mut kernel, Fast) }
            .map_err(|(_, error)| error)
            .unwrap();
        observe(&stack, roots.kernel_physical, WITNESS.0[0]);
        unsafe { installed.install() }.unwrap();
        observe(&stack, roots.target_physical, REPLACEMENT.0[0]);
        if roots.mode == Mode::Other {
            limen_server::metal::platform::boot::treaty::write(
                "OBS runtime-terminal owned: distinct target root\n",
            );
            unsafe { fault::invalid_stack() }
        }
        let (mut installed, error) = installed
            .detach(Fast)
            .err()
            .expect("target still installed");
        assert_eq!(error, TableError::State);
        unsafe { installed.restore() }.unwrap();
        observe(&stack, roots.kernel_physical, WITNESS.0[0]);
        roots.target = installed.detach(Fast).ok().unwrap();
    }
    unsafe { kernel.restore() }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    roots.kernel = kernel.detach(Fast).ok().unwrap();
    ORIGINAL
        .acquire(|slot| assert!(slot.replace(roots).is_none()))
        .unwrap();
}

fn observe(stack: &Range<usize>, physical: PhysicalAddress, value: u64) {
    let sp: usize;
    unsafe {
        asm!("mv {}, sp", out(reg) sp, options(nostack, nomem));
    }
    assert!(stack.contains(&sp));
    assert_eq!(Context::current(), Context::paged(FORMAT, physical));
    assert_eq!(unsafe { (ALIAS as *const u64).read_volatile() }, value);
}
