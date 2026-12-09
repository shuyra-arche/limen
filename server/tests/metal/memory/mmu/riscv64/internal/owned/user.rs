//! Real User mapping and capture on the installed Runtime vector.

use super::{FORMAT, Fast, LeafAccess, PAGE, Tree, extent, read_private};
use core::{arch::global_asm, cell::UnsafeCell};
use limen_server::{
    cross::continuation::{Current, Error as ContinuationError, UserStep},
    entry::hook::Binding,
    metal::{
        memory::mmu::internal::riscv64::{context::Context, map_user_page},
        platform::boot::treaty::write,
        processor::treaty::{
            RuntimeTrap, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserStart,
        },
    },
};
use limen_treaty::model::{InternalAddress, PhysicalAddress};

const TEXT: u64 = 0x4000_1000;
const STACK: u64 = 0x4000_3000;
const TOP: usize = (STACK + PAGE) as usize;

#[repr(C, align(4096))]
struct Stack(UnsafeCell<[u8; PAGE as usize]>);

// The guest reaches this stack only during the masked local witness.
unsafe impl Sync for Stack {}

static USER_STACK: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));
static HOOK: Binding<()> = Binding::new((), |_, _| panic!("unexpected User witness IRQ"));
static TRAP: RuntimeTrap = RuntimeTrap::new(HOOK.entry(), Sources::Software);

unsafe extern "C" {
    static limen_user_witness: u8;
    static limen_user_witness_first: u8;
    static limen_user_witness_second: u8;
    static limen_user_witness_fetch: u8;
    static limen_user_witness_store: u8;
}

global_asm!(
    r#"
    .pushsection .rodata.limen.user_witness, "a", @progbits
    .balign 4096
    .option push
    .option norvc
    .globl limen_user_witness
limen_user_witness:
    li tp, 0x25
    li gp, 0x37
    li a0, 11
    sd a0, -8(sp)
    .globl limen_user_witness_first
limen_user_witness_first:
    ecall
    ld a0, -8(sp)
    addi a0, a0, 10
    sd a0, -8(sp)
    .globl limen_user_witness_second
limen_user_witness_second:
    ecall
    .globl limen_user_witness_fetch
limen_user_witness_fetch:
    jr a0
    .globl limen_user_witness_store
limen_user_witness_store:
    sd zero, -8(a0)
    .option pop
    .balign 4096
    .popsection
"#
);

pub(super) fn map(tree: &mut Tree<'_>) {
    let text = (&raw const limen_user_witness).addr() as u64;
    let stack = USER_STACK.0.get().addr() as u64;
    for (address, physical, access) in [
        (TEXT, text, LeafAccess::ReadExecute),
        (STACK, stack, LeafAccess::ReadWrite),
    ] {
        let leaf = tree.node(0, address);
        tree.node(1, address);
        tree.node(2, address);
        let index = FORMAT.index(InternalAddress::new(address), 0).unwrap();
        // Both frames are exclusively reserved for this image, with
        // supervisor-only original aliases and separated RX/RW User leaves.
        unsafe {
            map_user_page(
                leaf.store,
                leaf.id,
                index,
                extent(physical, physical + PAGE),
                PhysicalAddress::new(physical),
                access,
                Fast,
            )
        }
        .unwrap();
        assert_eq!(
            read_private(leaf.store, leaf.id, index, Fast).unwrap(),
            FORMAT
                .user_page(PhysicalAddress::new(physical), access)
                .unwrap()
        );
    }
    let leaf = tree.find(0, STACK).unwrap();
    let guard = FORMAT.index(InternalAddress::new(STACK - PAGE), 0).unwrap();
    assert_eq!(read_private(leaf.store, leaf.id, guard, Fast).unwrap(), 0);
}

fn user_address(symbol: *const u8) -> usize {
    TEXT as usize + symbol.addr() - (&raw const limen_user_witness).addr()
}

fn enter_on(
    trap: &'static RuntimeTrap,
    root: Context,
    entry: usize,
    argument: usize,
) -> UserCapture {
    // The fixture owns the actual private pages mapped above and their fixed
    // image program; it does not stand in for the ordinary Room authority.
    let continuation = unsafe {
        trap.prepare_user(
            UserMemory {
                root,
                executable: TEXT as usize..(TEXT + PAGE) as usize,
                stack: STACK as usize..TOP,
            },
            UserStart {
                entry,
                stack: TOP,
                arguments: [argument, 0],
            },
        )
    }
    .ok()
    .unwrap();
    unsafe { trap.enter_user(continuation) }.ok().unwrap()
}

fn enter(root: Context, entry: usize, argument: usize) -> UserCapture {
    enter_on(&TRAP, root, entry, argument)
}

pub(super) fn before_yield(
    current: &Current,
    trap: &'static RuntimeTrap,
) -> (UserStep, UserContinuation) {
    let root = Context::current().unwrap();
    let first = current.user_step().unwrap();
    let return_to = current.user_step().unwrap();
    let saved = current
        .enter_user_step(first, || enter_on(trap, root, TEXT as usize, 0))
        .unwrap();
    assert_eq!(saved.report().arguments[0], 11);
    let next = saved.after_call().ok().unwrap();
    let continued = current
        .enter_user_step(return_to, || unsafe { trap.enter_user(next) })
        .unwrap()
        .ok()
        .unwrap();
    assert_eq!(continued.report().arguments[0], 21);
    let stale = current.user_step().unwrap();
    let first = current.user_step().unwrap();
    let saved = current
        .enter_user_step(first, || enter_on(trap, root, TEXT as usize, 0))
        .unwrap();
    assert_eq!(saved.report().arguments[0], 11);
    (stale, saved.after_call().ok().unwrap())
}

pub(super) fn after_yield(
    current: &Current,
    trap: &'static RuntimeTrap,
    (old, next): (UserStep, UserContinuation),
) {
    let stale = current.enter_user_step(old, || unsafe { trap.enter_user(next) });
    assert!(matches!(stale, Err(ContinuationError::Gone)));
    let marker = unsafe {
        USER_STACK
            .0
            .get()
            .cast::<u64>()
            .add(PAGE as usize / 8 - 1)
            .read_volatile()
    };
    assert_eq!(marker, 11);
    write("PASS Sv39 User return refused after original Room occupancy was replaced\n");
}

pub(super) fn check(root: Context) -> UserContinuation {
    assert_eq!(Context::current(), Some(root));
    unsafe { TRAP.install() }.unwrap();

    let first = enter(root, TEXT as usize, 0);
    let report = first.report();
    assert_eq!(report.cause, 8);
    assert_eq!(report.pc, user_address(&raw const limen_user_witness_first));
    assert_eq!(report.arguments[0], 11);
    assert_eq!(report.stack, TOP);
    assert_eq!((report.tp, report.gp), (0x25, 0x37));
    let second = unsafe { TRAP.enter_user(first.after_call().ok().unwrap()) }
        .ok()
        .unwrap();
    let report = second.report();
    assert_eq!(report.cause, 8);
    assert_eq!(
        report.pc,
        user_address(&raw const limen_user_witness_second)
    );
    assert_eq!(report.arguments[0], 21);
    assert_eq!(report.stack, TOP);
    assert_eq!((report.tp, report.gp), (0x25, 0x37));

    let kernel_code = (check as *const ()).addr();
    let fetch = user_address(&raw const limen_user_witness_fetch);
    for pc in [STACK as usize, kernel_code] {
        let denied = enter(root, fetch, pc);
        let report = denied.report();
        assert_eq!((report.cause, report.pc, report.address), (12, pc, pc));
        assert!(matches!(denied.after_call(), Err(UserError::Cause)));
    }

    let store = user_address(&raw const limen_user_witness_store);
    let guard = enter(root, store, STACK as usize);
    let report = guard.report();
    assert_eq!(
        (report.cause, report.pc, report.address),
        (15, store, STACK as usize - 8)
    );
    assert!(matches!(guard.after_call(), Err(UserError::Cause)));
    assert_eq!(Context::current(), Some(root));
    write("PASS Sv39 User Runtime capture, return, K RX/NX/Guard denied\n");
    enter(root, TEXT as usize, 0).after_call().ok().unwrap()
}

pub(super) fn reject_wrong_root(saved: UserContinuation) {
    assert_eq!(Context::current(), Some(Context::BARE));
    // The saved frame and its original root are retained in an unused
    // nomination; the wrong local translation cannot issue the return.
    assert!(matches!(
        unsafe { TRAP.enter_user(saved) },
        Err(UserError::Root)
    ));
    write("PASS Sv39 captured User return refused after native root withdrawal\n");
}
