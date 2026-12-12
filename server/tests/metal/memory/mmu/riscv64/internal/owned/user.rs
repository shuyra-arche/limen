//! Real User mapping and capture on the installed Runtime vector.

use super::{CellPage, FORMAT, Fast, LeafAccess, PAGE, Tree, Usage, extent, read_private};
use core::{arch::global_asm, cell::UnsafeCell};
use metal_riscv64::mmu::format::Descriptors;
use {
    limen_server::{
        cross::continuation::{Current, Error as ContinuationError, UserStep},
        entry::hook::Binding,
    },
    metal::{
        boot::treaty::write,
        memory::mmu::internal::riscv64::{context::Context, map_user_page},
        processor::treaty::{
            RuntimeTrap, Sources, UserCapture, UserContinuation, UserError, UserMemory, UserStart,
        },
    },
};
use {
    limen_treaty::start::{Description, PROFILE, Workspace},
    metal::model::{ByteLength, InternalAddress, PhysicalAddress},
};

const TEXT: u64 = 0x4000_1000;
const STACK: u64 = 0x4000_3000;
const ARGUMENTS: u64 = 0x4000_5000;
const BOOT_INPUT: u64 = ROUTE_CASES + 4000;
const BOOT_OUTPUT: u64 = STACK + 64;
const PAGEABLE_INPUT: u64 = 0x4000_7100;
const PAGEABLE_OUTPUT: u64 = PAGEABLE_INPUT + 128;
const DYNAMIC: u64 = ARGUMENTS + PAGE;
const ROUTE_CASES: u64 = 0x4000_8000;
const OBSERVER_CASES: u64 = ROUTE_CASES + 3000;
const OBSERVER_STACK: u64 = 0x4000_a000;
const DYNAMIC_WORD: u64 = 0x17b1_95aa_7941;
const START_BYTES: u64 = 88;
const APP_WORD: u64 = 0x4c69_6d65_6e;
const TOP: usize = (STACK + PAGE) as usize;

#[repr(C, align(4096))]
struct Stack(UnsafeCell<[u8; PAGE as usize]>);

// The guest reaches this stack only during the masked local witness.
unsafe impl Sync for Stack {}

static ROUTES: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));
static OBSERVATION_STACK: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));
static USER_STACK: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));

#[repr(C, align(4096))]
struct ReadOnly([u64; PAGE as usize / 8]);
static DYNAMIC_PAGE: ReadOnly = ReadOnly([DYNAMIC_WORD; PAGE as usize / 8]);

// Two-word parameter table followed by canonical Start v2. This is
// immutable linked data, not a claim about a live provider or first issue.
static START: ReadOnly = {
    let mut words = [0; PAGE as usize / 8];
    words[0] = ARGUMENTS + 16;
    words[1] = START_BYTES;
    words[2] = u64::from_le_bytes(*b"SHYRSTRT");
    words[3] = 2;
    words[4] = START_BYTES;
    words[5] = PROFILE;
    words[6] = 1;
    words[9] = 8;
    words[12] = APP_WORD;
    ReadOnly(words)
};
static HOOK: Binding<()> = Binding::new((), |_, _| panic!("unexpected User witness IRQ"));
static TRAP: RuntimeTrap = RuntimeTrap::new(HOOK.entry(), Sources::Software);

unsafe extern "C" {
    static limen_user_witness: u8;
    static limen_user_witness_first: u8;
    static limen_user_witness_second: u8;
    static limen_user_witness_fetch: u8;
    static limen_user_witness_load: u8;
    static limen_user_witness_store: u8;
    static limen_user_witness_start: u8;
    static limen_user_witness_start_call: u8;
    static limen_user_unit_start: u8;
    static limen_faulting_user_unit: u8;
    static limen_user_pager_start: u8;
    static limen_user_pager_load: u8;
    static limen_user_pager_writer: u8;
    static limen_user_pager_store: u8;
    static limen_user_identify_start: u8;
    static limen_user_submit_start: u8;
    static limen_user_pageable_call: u8;
    static limen_user_timer_start: u8;
    static limen_user_timer_wait: u8;
    static limen_user_timer_done: u8;
    static limen_user_ipi_start: u8;
    static limen_user_ipi_post: u8;
    static limen_user_ipi_wait: u8;
    static limen_user_ipi_done: u8;
    static limen_published_timed: u8;
    static limen_published_wait_first: u8;
    static limen_published_wait_first_end: u8;
    static limen_published_wait_second: u8;
    static limen_published_wait_second_end: u8;
    static limen_published_doorbell: u8;
    static limen_peer_funded_user: u8;
    static limen_published_doorbell_wait_first: u8;
    static limen_published_doorbell_wait_first_end: u8;
    static limen_published_doorbell_wait_second: u8;
    static limen_published_doorbell_wait_second_end: u8;
    static limen_published_plic: u8;
    static limen_published_plic_wait_first: u8;
    static limen_published_plic_wait_first_end: u8;
    static limen_published_plic_wait_second: u8;
    static limen_published_plic_wait_second_end: u8;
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
    .globl limen_user_witness_load
limen_user_witness_load:
    ld a0, 0(a0)
    ecall
    .globl limen_user_witness_store
limen_user_witness_store:
    sd zero, -8(a0)
    .globl limen_user_witness_start
limen_user_witness_start:
    li t0, 2
    bne a1, t0, .Lbad_start
    ld t1, 0(a0)
    ld t2, 8(a0)
    li t0, {start_bytes}
    bne t2, t0, .Lbad_start
    ld t3, 0(t1)
    li t0, {magic}
    bne t3, t0, .Lbad_start
    ld t3, 24(t1)
    li t0, {profile}
    bne t3, t0, .Lbad_start
    ld a0, 80(t1)
    .globl limen_user_witness_start_call
limen_user_witness_start_call:
    ecall
.Lbad_start:
    mv a0, zero
    j limen_user_witness_start_call

    .globl limen_user_unit_start
limen_user_unit_start:
    // Read the actual initial readonly Start pair and application word.
    li t0, 2
    bne a1, t0, .Lbad_unit
    ld t1, 0(a0)
    ld t2, 80(t1)
    li t0, {app_word}
    bne t2, t0, .Lbad_unit
    // Request(destination=0, sequence=1, Yield, zero arguments).
    li a7, {request}
    mv a0, zero
    li a1, 1
    li a2, 1
    mv a3, zero
    mv a4, zero
    mv a5, zero
    ecall
    li t0, 0x40000
    bne a0, t0, .Lbad_unit
    // Recall the original completed result, then Forget it.
    li a7, {recall}
    mv a0, zero
    li a1, 1
    mv a2, zero
    ecall
    li t0, 0x40000
    bne a0, t0, .Lbad_unit
    li a7, {forget}
    li a1, 1
    mv a0, zero
    ecall
    li t0, 0x60000
    bne a0, t0, .Lbad_unit
    li a3, 0x6d5
    j .Lexit_unit
.Lbad_unit:
    mv a3, zero
.Lexit_unit:
    li a7, {request}
    mv a0, zero
    mv a1, zero
    li a2, 2
    mv a4, zero
    mv a5, zero
    ecall
    // Exit must not return to User.
    unimp

    .globl limen_faulting_user_unit
limen_faulting_user_unit:
    sd zero, 0(zero)
    unimp

    .globl limen_user_pager_start
limen_user_pager_start:
    li t0, 0x40007008
    .globl limen_user_pager_load
limen_user_pager_load:
    ld a3, 0(t0)
    li a7, {request}
    mv a0, zero
    mv a1, zero
    li a2, 2
    mv a4, zero
    mv a5, zero
    ecall
    unimp

    .globl limen_user_pager_writer
limen_user_pager_writer:
    li t0, 0x400071e0
    li t1, 0x746
    .globl limen_user_pager_store
limen_user_pager_store:
    sd t1, 0(t0)
    ld a3, 0(t0)
    j .Lexit_unit

    .globl limen_user_identify_start
limen_user_identify_start:
    mv s2, a0
.Lidentify_batch:
    ld s0, 0(s2)
    ld s1, 8(s2)
.Lidentify_case:
    ld a0, 0(s0)
    mv a1, zero
    li a2, 2
    ld a3, 8(s0)
    ld a4, 16(s0)
    ld a5, 24(s0)
    li a7, {recall}
    ecall
    ld t0, 32(s0)
    bne a0, t0, .Lbad_unit
    ld t0, 40(s0)
    bne a1, t0, .Lbad_unit
    ld t0, 48(s0)
    bne a2, t0, .Lbad_unit
    addi s0, s0, 56
    addi s1, s1, -1
    bnez s1, .Lidentify_case
    ld t0, 16(s2)
    beqz t0, .Lidentify_done
    li a7, {request}
    mv a0, zero
    li a1, 1
    li a2, 1
    mv a3, zero
    mv a4, zero
    mv a5, zero
    ecall
    li t0, 0x40000
    bne a0, t0, .Lbad_unit
    j .Lidentify_batch
.Lidentify_done:
    li a3, 0x723
    j .Lexit_unit

    .globl limen_user_pageable_call
limen_user_pageable_call:
    li t0, {pageable_input}
    li t1, {inspect_operation}
    sd t1, 0(t0)
    sd zero, 8(t0)
    .globl limen_user_submit_start
limen_user_submit_start:
    ld s0, 0(a0)
    ld s1, 8(a0)
    addi s2, a0, 16
.Lsubmit_case:
    ld a7, 0(s0)
    ld a0, 8(s0)
    ld a1, 16(s0)
    ld a2, 24(s0)
    ld a3, 32(s0)
    ld a4, 40(s0)
    ld a5, 48(s0)
    ecall
    ld t0, 56(s0)
    bne a0, t0, .Lsubmit_bad_tag
    ld t0, 64(s0)
    bne a1, t0, .Lbad_unit
    ld t0, 72(s0)
    bne a2, t0, .Lbad_unit
    li t0, 0x4000a
    bne a0, t0, .Lsubmit_copied
    ld t0, 40(s0)
    li t1, {pageable_output}
    bne t0, t1, .Lsubmit_next
    ld t1, 0(t0)
    bnez t1, .Lbad_unit
.Lsubmit_copied:
    li t0, 0x40000
    bne a0, t0, .Lsubmit_next
    li t0, 16
    beq a1, t0, .Lsubmit_wait_words
    li t0, 40
    bne a1, t0, .Lsubmit_next
    ld t0, 0(s0)
    srli t0, t0, 40
    andi t0, t0, 255
    li t1, 2
    beq t0, t1, .Linspect_recall
    ld t0, 40(s0)
    j .Linspect_begin
.Linspect_recall:
    ld t0, 32(s0)
.Linspect_begin:
    mv t1, s2
    addi t2, s2, 40
.Linspect_words:
    ld t3, 0(t0)
    ld t4, 0(t1)
    bne t3, t4, .Lbad_unit
    addi t0, t0, 8
    addi t1, t1, 8
    bne t1, t2, .Linspect_words
    // Reset the exact output so the next successful transfer must write.
    sd zero, -40(t0)
    j .Lsubmit_next
.Lsubmit_wait_words:
    ld t0, 32(s0)
    ld t1, 0(t0)
    li t2, 1
    bne t1, t2, .Lbad_unit
    ld t1, 8(t0)
    bnez t1, .Lbad_unit
    sd zero, 0(t0)
.Lsubmit_next:
    addi s0, s0, 80
    addi s1, s1, -1
    bnez s1, .Lsubmit_case
    li a3, 0x759
    j .Lexit_unit
.Lsubmit_bad_tag:
    slli a3, s1, 32
    or a3, a3, a0
    j .Lexit_unit
    .globl limen_user_timer_start
limen_user_timer_start:
    li s7, 0x5b93
    li tp, 0x25
    li gp, 0x37
    li a3, 0x725
    ecall
    .globl limen_user_timer_wait
limen_user_timer_wait:
    ld t2, 0(a0)
    beqz t2, limen_user_timer_wait
    .globl limen_user_timer_done
limen_user_timer_done:
    li t0, 0x5b93
    bne s7, t0, .Ltimer_bad
    li t0, 0x725
    bne a3, t0, .Ltimer_bad
    mv a0, a3
    ecall
.Ltimer_bad:
    mv a0, zero
    ecall
    .globl limen_user_ipi_start
limen_user_ipi_start:
    li s7, 0x19b7
    li tp, 0x25
    li gp, 0x37
    li a3, 0x135
    ecall
    .globl limen_user_ipi_post
limen_user_ipi_post:
    li t0, 1
    amoswap.d.rl zero, t0, (a0)
    .globl limen_user_ipi_wait
limen_user_ipi_wait:
    ld t2, 0(a0)
    li t1, 2
    bne t2, t1, limen_user_ipi_wait
    .globl limen_user_ipi_done
limen_user_ipi_done:
    li t0, 0x19b7
    bne s7, t0, .Lipi_bad
    li t0, 0x135
    bne a3, t0, .Lipi_bad
    mv a0, a3
    ecall
.Lipi_bad:
    mv a0, zero
    ecall
    .globl limen_published_timed
limen_published_timed:
    li tp, 0x4b
    li gp, 0x5d
    li s7, 0x512
    rdtime t0
    li t1, 1000000
    add t1, t1, t0
    .globl limen_published_wait_first
limen_published_wait_first:
    rdtime t0
    bltu t0, t1, limen_published_wait_first
    .globl limen_published_wait_first_end
limen_published_wait_first_end:
    li a7, {request}
    li a0, 0
    li a1, 1
    li a2, 1
    li a3, 0
    li a4, 0
    li a5, 0
    ecall
    li t0, 0x40000
    bne a0, t0, .Lbad_unit
    rdtime t0
    li t1, 1000000
    add t1, t1, t0
    .globl limen_published_wait_second
limen_published_wait_second:
    rdtime t0
    bltu t0, t1, limen_published_wait_second
    .globl limen_published_wait_second_end
limen_published_wait_second_end:
    li t0, 0x512
    bne s7, t0, .Lbad_unit
    li t0, 0x4b
    bne tp, t0, .Lbad_unit
    li t0, 0x5d
    bne gp, t0, .Lbad_unit
    li a3, 0x74a
    j .Lexit_unit
    .globl limen_peer_funded_user
limen_peer_funded_user:
    li s7, 0x762
    li tp, 0x63
    li s0, {doorbell_word}
    li t0, 1
    amoswap.d.rl zero, t0, (s0)
.Lpeer_user_wait:
    ld t0, 0(s0)
    li t1, 2
    bne t0, t1, .Lpeer_user_wait
    li t0, 0x762
    bne s7, t0, .Lbad_unit
    li t0, 0x63
    bne tp, t0, .Lbad_unit
    li a3, 0x762
    j .Lexit_unit
    .globl limen_published_doorbell
limen_published_doorbell:
    li tp, 0x64
    li gp, 0x71
    li s7, 0x4d52
    li s0, {doorbell_word}
    li t0, 1
    amoswap.d.rl zero, t0, (s0)
    .globl limen_published_doorbell_wait_first
limen_published_doorbell_wait_first:
    ld t0, 0(s0)
    li t1, 2
    bne t0, t1, limen_published_doorbell_wait_first
    .globl limen_published_doorbell_wait_first_end
limen_published_doorbell_wait_first_end:
    li a7, {request}
    li a0, 0
    li a1, 1
    li a2, 1
    li a3, 0
    li a4, 0
    li a5, 0
    ecall
    li t0, 0x40000
    bne a0, t0, .Lbad_unit
    ld t0, 0(s0)
    li t1, 5
    bne t0, t1, .Lbad_unit
    li t0, 6
    amoswap.d.rl zero, t0, (s0)
    .globl limen_published_doorbell_wait_second
limen_published_doorbell_wait_second:
    ld t0, 0(s0)
    li t1, 7
    bne t0, t1, limen_published_doorbell_wait_second
    .globl limen_published_doorbell_wait_second_end
limen_published_doorbell_wait_second_end:
    li t0, 0x4d52
    bne s7, t0, .Lbad_unit
    li t0, 0x64
    bne tp, t0, .Lbad_unit
    li t0, 0x71
    bne gp, t0, .Lbad_unit
    li a3, 0x751
    j .Lexit_unit
    .globl limen_published_plic
limen_published_plic:
    li tp, 0x54
    li gp, 0x72
    li s7, 0x67e5
    li s0, {plic_word}
    .globl limen_published_plic_wait_first
limen_published_plic_wait_first:
    ld t0, 0(s0)
    li t1, 1
    bne t0, t1, limen_published_plic_wait_first
    .globl limen_published_plic_wait_first_end
limen_published_plic_wait_first_end:
    li a7, {request}
    li a0, 0
    li a1, 1
    li a2, 1
    li a3, 0
    li a4, 0
    li a5, 0
    ecall
    li t0, 0x40000
    bne a0, t0, .Lbad_unit
    .globl limen_published_plic_wait_second
limen_published_plic_wait_second:
    ld t0, 0(s0)
    li t1, 2
    bne t0, t1, limen_published_plic_wait_second
    .globl limen_published_plic_wait_second_end
limen_published_plic_wait_second_end:
    li t0, 0x67e5
    bne s7, t0, .Lbad_unit
    li t0, 0x54
    bne tp, t0, .Lbad_unit
    li t0, 0x72
    bne gp, t0, .Lbad_unit
    li a3, 0x781
    j .Lexit_unit
    .option pop
    .balign 4096
    .popsection
"#,
    doorbell_word = const STACK + 8,
    plic_word = const STACK + 16,
    pageable_input = const PAGEABLE_INPUT,
    pageable_output = const PAGEABLE_OUTPUT,
    inspect_operation = const limen_treaty::routing::InspectRoute::OPERATION,
    start_bytes = const START_BYTES,
    magic = const u64::from_le_bytes(*b"SHYRSTRT"),
    profile = const PROFILE,
    app_word = const APP_WORD,
    request = const limen_treaty::control::REQUEST,
    recall = const limen_treaty::control::RECALL,
    forget = const limen_treaty::control::FORGET,
);

pub(super) fn map(tree: &mut Tree<'_>) {
    let text = (&raw const limen_user_witness).addr() as u64;
    let stack = USER_STACK.0.get().addr() as u64;
    for (address, physical, access) in [
        (TEXT, text, LeafAccess::ReadExecute),
        (STACK, stack, LeafAccess::ReadWrite),
        (
            OBSERVER_STACK,
            OBSERVATION_STACK.0.get().addr() as u64,
            LeafAccess::ReadWrite,
        ),
        (
            ROUTE_CASES,
            ROUTES.0.get().addr() as u64,
            LeafAccess::ReadOnly,
        ),
        (
            ARGUMENTS,
            (&raw const START).addr() as u64,
            LeafAccess::ReadOnly,
        ),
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

pub(super) fn appoint_boot_words(owner: &mut super::Custody<'_, '_>) {
    use core::mem::MaybeUninit;
    use metal::memory::mmu::internal::BootWords;
    static mut WORDS: MaybeUninit<BootWords> = MaybeUninit::uninit();
    static mut SECOND: MaybeUninit<BootWords> = MaybeUninit::uninit();
    // The case table never reaches this separate, immutable input position.
    let cases = ROUTES.0.get().cast::<u8>();
    unsafe {
        cases
            .add((BOOT_INPUT - ROUTE_CASES) as usize)
            .cast::<[u64; 2]>()
            .write(limen_treaty::routing::InspectRoute::INPUT);
    }
    let input = cases.addr() as u64;
    let output = USER_STACK.0.get().addr() as u64;
    let input = (
        InternalAddress::new(BOOT_INPUT),
        extent(input, input + PAGE),
    );
    let output = (
        InternalAddress::new(BOOT_OUTPUT),
        extent(output, output + PAGE),
    );
    unsafe { owner.appoint_boot_input::<6>(input, output, &mut *(&raw mut WORDS), Fast) }
        .map_err(|(_, error)| error)
        .unwrap();
    assert!(matches!(
        unsafe { owner.appoint_boot_words(input, output, &mut *(&raw mut SECOND), Fast) },
        Err((_, limen_server::basis::nest::Error::Busy))
    ));
}

pub(super) fn boot_words_on_peer(
    current: &mut Current,
) -> (
    limen_server::cross::continuation::BootOutput,
    limen_server::basis::room::Occupancy,
) {
    assert_eq!(
        current.read_boot_words(BOOT_INPUT),
        Ok(limen_treaty::routing::InspectRoute::INPUT)
    );
    assert_eq!(
        current.read_boot_words(BOOT_INPUT + 8),
        Err(ContinuationError::Protection)
    );
    assert!(matches!(
        current.prepare_boot_output(STACK),
        Err(ContinuationError::Protection)
    ));
    (
        current.prepare_boot_output(STACK + 64).unwrap(),
        current.occupancy().unwrap(),
    )
}

pub(super) fn boot_words_after_dispatch(
    current: &mut Current,
    returned: (
        limen_server::cross::continuation::BootOutput,
        limen_server::basis::room::Occupancy,
    ),
) {
    let (output, previous) = returned;
    let resumed = current.occupancy().unwrap();
    assert_eq!(resumed.unit(), previous.unit());
    assert_ne!(resumed, previous);
    let words = [0x441, 0x442, 0x443, 0x444, 0x445];
    current.write_boot_words(output, words).unwrap();
    let kernel_alias = USER_STACK.0.get().cast::<u8>();
    for (index, expected) in words.into_iter().enumerate() {
        let found = unsafe {
            kernel_alias
                .add(64 + index * 8)
                .cast::<u64>()
                .read_volatile()
        };
        assert_eq!(u64::from_le(found), expected);
    }
    let original = current.prepare_boot_output(STACK + 64).unwrap();
    current.write_boot_words(original, [0; 5]).unwrap();
    write(
        "PASS boot Buffer binding: actual shared Peer read, exact output reacquired after a real new Room occupancy\n",
    );
}

pub(super) fn check_buffer_words(active: &mut Usage<'_, '_, CellPage>) {
    use core::arch::asm;
    use metal::memory::mmu::table::TableError;
    let reading = (&raw const START).addr() as u64;
    let writing = USER_STACK.0.get().addr() as u64;
    let input = extent(reading, reading + PAGE);
    let output = extent(writing, writing + PAGE);
    let argument = InternalAddress::new(ARGUMENTS);
    let address = InternalAddress::new(STACK + PAGE - 48);
    assert_eq!(
        unsafe { active.read_user_words::<6>(InternalAddress::new(STACK), output, Fast) },
        Err(TableError::Layout),
    );
    let original = unsafe { active.read_user_words::<5>(address, output, Fast) }.unwrap();
    let words = [0x1283, 0x4576, 0x9801, 0x3004, 0x2205];
    assert_eq!(
        unsafe { active.read_user_words::<2>(argument, input, Fast) },
        Ok([ARGUMENTS + 16, START_BYTES]),
    );
    assert_eq!(
        unsafe { active.read_user_words::<2>(argument, output, Fast) },
        Err(TableError::Scope),
    );
    // The same physical bytes additionally have a supervisor-only alias.
    // SUM would let software read it. The original PTE gate must refuse it.
    assert_eq!(
        unsafe { active.read_user_words::<2>(InternalAddress::new(reading), input, Fast) },
        Err(TableError::Scope),
    );
    assert_eq!(
        unsafe { active.write_user_words(argument, input, words, Fast) },
        Err(TableError::Scope),
    );
    assert_eq!(
        unsafe { active.read_user_words::<1>(InternalAddress::new(STACK - PAGE), output, Fast) },
        Err(TableError::Scope),
    );
    assert_eq!(
        unsafe {
            active.read_user_words::<2>(InternalAddress::new(STACK + PAGE - 8), output, Fast)
        },
        Err(TableError::Scope),
    );
    assert_eq!(
        unsafe { active.read_user_words::<1>(InternalAddress::new(STACK + 4), output, Fast) },
        Err(TableError::Layout),
    );
    let status = || {
        let value: usize;
        unsafe { asm!("csrr {}, sstatus", out(reg) value, options(nomem, nostack)) };
        value & ((1 << 18) | 2)
    };
    assert_eq!(status(), 0);
    unsafe { active.write_user_words(address, output, words, Fast) }.unwrap();
    let physical = USER_STACK.0.get().cast::<u8>();
    for (index, expected) in words.into_iter().enumerate() {
        let offset = PAGE as usize - 48 + index * 8;
        let actual = unsafe { physical.add(offset).cast::<u64>().read_volatile() };
        assert_eq!(u64::from_le(actual), expected);
    }
    assert_eq!(
        unsafe { active.read_user_words::<5>(address, output, Fast) },
        Ok(words)
    );
    assert_eq!(status(), 0);
    unsafe { active.write_user_words(address, output, original, Fast) }.unwrap();
    write(
        "PASS exact User buffer words: owned Sv39 leaf, supervisor alias and readonly/guard/cross-page denied, SUM restored\n",
    );
}

pub(super) fn reject_inactive_buffer(active: &mut Usage<'_, '_, CellPage>) {
    use metal::memory::mmu::table::TableError;
    assert_eq!(Context::current(), Some(Context::BARE));
    let reading = (&raw const START).addr() as u64;
    assert_eq!(
        unsafe {
            active.read_user_words::<2>(
                InternalAddress::new(ARGUMENTS),
                extent(reading, reading + PAGE),
                Fast,
            )
        },
        Err(TableError::State),
    );
}

fn user_address(symbol: *const u8) -> usize {
    TEXT as usize + symbol.addr() - (&raw const limen_user_witness).addr()
}

fn enter_on(
    trap: &'static RuntimeTrap,
    root: Context,
    entry: usize,
    arguments: [usize; 2],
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
                arguments,
            },
        )
    }
    .ok()
    .unwrap();
    unsafe { trap.enter_user(continuation) }.ok().unwrap()
}

fn enter(root: Context, entry: usize, argument: usize) -> UserCapture {
    enter_on(&TRAP, root, entry, [argument, 0])
}

pub(super) fn before_yield(
    current: &Current,
    trap: &'static RuntimeTrap,
) -> (UserStep, UserContinuation) {
    let root = Context::current().unwrap();
    let first = current.user_step().unwrap();
    let return_to = current.user_step().unwrap();
    let saved = current
        .enter_user_step(first, || enter_on(trap, root, TEXT as usize, [0, 0]))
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
        .enter_user_step(first, || enter_on(trap, root, TEXT as usize, [0, 0]))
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

fn check_start(root: Context) {
    let mut encoded = [0; START_BYTES as usize];
    let argument = APP_WORD.to_le_bytes();
    let length = Description {
        clock_domain: 1,
        handles: &[],
        routes: &[],
        arguments: &argument,
    }
    .write(
        &mut encoded,
        Workspace {
            handles: &mut [],
            identities: &mut [],
        },
    )
    .unwrap();
    assert_eq!(length, START_BYTES as usize);
    // START is initialized for the complete immutable image page.
    let image =
        unsafe { core::slice::from_raw_parts((&raw const START).cast::<u8>(), PAGE as usize) };
    assert_eq!(&image[16..16 + length], &encoded);
    assert!(image[16 + length..].iter().all(|byte| *byte == 0));

    let entered = enter_on(
        &TRAP,
        root,
        user_address(&raw const limen_user_witness_start),
        [ARGUMENTS as usize, 2],
    )
    .report();
    assert_eq!(entered.cause, 8);
    assert_eq!(
        entered.pc,
        user_address(&raw const limen_user_witness_start_call)
    );
    assert_eq!(entered.arguments[0], APP_WORD as usize);

    let store = user_address(&raw const limen_user_witness_store);
    let write_denied = enter(root, store, ARGUMENTS as usize + 8).report();
    assert_eq!(
        (write_denied.cause, write_denied.pc, write_denied.address),
        (15, store, ARGUMENTS as usize)
    );
    write("PASS Sv39 User reads the Start v2 pair and readonly block\n");
}

pub(super) fn check(root: Context) -> UserContinuation {
    assert_eq!(Context::current(), Some(root));
    unsafe { TRAP.install() }.unwrap();
    check_start(root);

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

pub(super) fn check_live_translation(active: &mut Usage<'_, '_, CellPage>, root: Context) {
    use {
        limen_server::basis::cell::table::TableError,
        metal::memory::mmu::{internal::TranslationPhase, treaty::Privilege},
    };
    let address = InternalAddress::new(DYNAMIC);
    let physical = PhysicalAddress::new((&raw const DYNAMIC_PAGE).addr() as u64);
    let bytes = ByteLength::new(PAGE);
    let load = user_address(&raw const limen_user_witness_load);
    let missing = enter(root, load, DYNAMIC as usize).report();
    assert_eq!(
        (missing.cause, missing.pc, missing.address),
        (13, load, DYNAMIC as usize)
    );
    for outside in [0, super::ALIAS + PAGE] {
        assert!(matches!(
            active.prepare_user_translation(
                InternalAddress::new(outside),
                physical,
                bytes,
                LeafAccess::ReadOnly,
                Fast,
            ),
            Err(TableError::Scope)
        ));
    }
    let mut translation = active
        .prepare_user_translation(address, physical, bytes, LeafAccess::ReadOnly, Fast)
        .unwrap();
    assert_eq!(translation.privilege(), Privilege::User);
    assert_eq!(translation.phase(), TranslationPhase::Prepared);
    // The dedicated immutable page stays live until this local use retires.
    unsafe { active.install_translation(&mut translation, Fast) }.unwrap();
    assert_eq!(translation.phase(), TranslationPhase::Active);
    let read = enter(root, load, DYNAMIC as usize).report();
    assert_eq!(
        (read.cause, read.pc, read.arguments[0]),
        (8, load + 4, DYNAMIC_WORD as usize)
    );
    let store = user_address(&raw const limen_user_witness_store);
    let denied = enter(root, store, DYNAMIC as usize + 8).report();
    assert_eq!(
        (denied.cause, denied.pc, denied.address),
        (15, store, DYNAMIC as usize)
    );
    unsafe { active.remove_translation(&mut translation, Fast) }.unwrap();
    assert_eq!(translation.phase(), TranslationPhase::Removed);
    let gone = enter(root, load, DYNAMIC as usize).report();
    assert_eq!(
        (gone.cause, gone.pc, gone.address),
        (13, load, DYNAMIC as usize)
    );
    write("PASS live User translation admits only the actual readonly page until removal\n");
}

pub(super) fn check_recovered_read(address: u64, value: Option<u64>) {
    let root = Context::current().unwrap();
    let load = user_address(&raw const limen_user_witness_load);
    let read = enter(root, load, address as usize).report();
    match value {
        Some(value) => {
            assert_eq!(
                (read.cause, read.pc, read.arguments[0]),
                (8, load + 4, value as usize)
            );
            let store = user_address(&raw const limen_user_witness_store);
            let denied = enter(root, store, address as usize + 8).report();
            assert_eq!(
                (denied.cause, denied.pc, denied.address),
                (15, store, address as usize)
            );
        }
        None => assert_eq!(
            (read.cause, read.pc, read.address),
            (13, load, address as usize)
        ),
    }
}

pub(super) fn pager_image() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_user_pager_start),
        stack: TOP,
        arguments: ARGUMENTS as usize,
        argument_count: 2,
        executable: (TEXT as usize, (TEXT + PAGE) as usize),
        writable_stack: (STACK as usize, TOP),
        readonly: (ARGUMENTS as usize, (ARGUMENTS + PAGE) as usize),
    }
}

pub(super) fn unit_image() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_user_unit_start),
        ..pager_image()
    }
}

pub(super) fn pager_writer() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_user_pager_writer),
        ..pager_image()
    }
}

pub(super) fn pager_store() -> u64 {
    user_address(&raw const limen_user_pager_store) as u64
}

pub(super) fn pager_load() -> u64 {
    user_address(&raw const limen_user_pager_load) as u64
}

pub(super) fn check_unit(
    execution: &'static guest::execution::Resident,
    deck: limen_server::basis::nest::DeckId,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
) {
    use {
        limen_server::{
            basis::{
                cage::{CageStorage, CloseProgress},
                unit::{End, ExecutionCause, ExecutionFault, FaultReason, Lifecycle},
            },
            cross::{
                admission,
                continuation::ending,
                fault,
                founding::{Error, create_user_local},
                occupancy::{entry, leave},
            },
        },
        metal::processor::treaty::{PageFaultCause, PageFaultOrigin, user::Image},
    };

    static CAGE: CageStorage = CageStorage::new();
    let cage = CAGE.create().unwrap();
    let image = unit_image();
    // An invalid pointer is refused before taking a Seat or binding a Cage.
    let bad = Image {
        arguments: TOP - 8,
        ..image
    };
    assert_eq!(
        unsafe {
            create_user_local(
                &execution.units,
                limen_server::entry::hook::user(bad),
                binding,
                permit,
                cage.reference(),
            )
        },
        Err(Error::State)
    );
    // The guest holds the original three User pages and the exact deck and
    // Cage used by this first published User Unit.
    let unit = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            cage.reference(),
        )
    }
    .unwrap();
    assert!(execution.units.cage(unit) == Ok(Some(cage.reference())));
    assert_eq!(execution.units.context(unit), Ok(Some(deck)));
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let dispatch = |original| {
        let occupancy = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupancy.unit(), unit);
        assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
        if let Some(original) = original {
            // Exit has given up the CPU but Room still owes settlement
            // of this exact Park. An older Yield is not that evidence.
            assert_eq!(
                ending::finish_end(&execution.units, &execution.room, unit),
                Err(ending::Error::Busy)
            );
            assert!(
                leave::vacate(
                    &execution.units,
                    &execution.room,
                    &execution.dispatchers,
                    original,
                )
                .is_err()
            );
        }
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupancy,
        )
        .unwrap();
        occupancy
    };
    let yielded = dispatch(None);
    let ended = dispatch(Some(yielded));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Ending));
    assert_eq!(yielded.admission(), ended.admission());
    assert_ne!(yielded, ended);
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: 0x6d5 })
    );
    write("PASS User Exit intent kept the original Room Park until its exact Leave\n");
    let fault_pc = user_address(&raw const limen_faulting_user_unit);
    let image = Image {
        entry: fault_pc,
        ..image
    };
    let bad = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            cage.reference(),
        )
    }
    .unwrap();
    admission::submit(&execution.units, &execution.room, bad).unwrap();
    let receipt = entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .unwrap();
    assert_eq!(receipt.unit(), bad);
    assert_eq!(execution.units.lifecycle(bad), Ok(Lifecycle::Living));
    let report = execution
        .dispatchers
        .pending_page_fault(receipt)
        .unwrap()
        .unwrap();
    assert_eq!(report.origin, PageFaultOrigin::User);
    assert_eq!(report.pc, InternalAddress::new(fault_pc as u64));
    assert_eq!(report.address, InternalAddress::new(0));
    assert_eq!(report.cause, PageFaultCause::Store);
    assert_eq!(report.processor.get(), receipt.processor());
    assert_eq!(
        execution.dispatchers.pending_page_fault(ended).unwrap(),
        None
    );
    assert!(
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            receipt,
        )
        .is_err()
    );
    assert!(matches!(
        fault::Stopped::discover(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            receipt,
        ),
        Err(fault::Error::Unsupported)
    ));
    fault::end_page_fault(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        receipt,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, bad).unwrap();
    assert_eq!(
        execution.units.reap(bad),
        Ok(End::Faulted(ExecutionFault {
            instruction: Some(InternalAddress::new(fault_pc as u64)),
            cause: ExecutionCause::Page,
            reason: FaultReason::NoRecoveryPath,
        }))
    );
    write("PASS Native User fault receipt settled as End without retry or supervisor downgrade\n");
    cage.begin_close().unwrap();
    assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    write(
        "PASS published User8004 Unit with Seat/Cage, Start v2, Yield/Recall/Forget and terminal Exit\n",
    );
}

#[inline(never)]
pub(super) fn check_route(
    execution: &'static guest::execution::Resident,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
    records: &'static super::PendPool<super::RouteGrant>,
) {
    use {
        limen_server::{
            basis::{
                cage::{self, CageStorage, CloseProgress, ObjectProgress},
                pend::{RecordCursor, RecordDiscovery},
                unit::End,
            },
            cross::{
                admission,
                continuation::ending,
                founding::create_user_local,
                holding::CageSource,
                occupancy::{entry, leave},
            },
            units::{
                execution::ExecutionProvider,
                request::{self, ReceiptRights, RouteSlot, RouteTarget},
            },
        },
        metal::processor::treaty::user::Image,
    };

    static ISSUER: CageStorage = CageStorage::new();
    static TARGET: CageStorage = CageStorage::new();
    static FULL: RouteSlot = RouteSlot::new();
    static STATUS: RouteSlot = RouteSlot::new();
    let issuer = ISSUER.create().unwrap();
    let target = TARGET.create().unwrap();
    let provider = ExecutionProvider::new(&execution.units).unwrap();
    let image = Image {
        entry: user_address(&raw const limen_user_identify_start),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let create = || unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            target.reference(),
        )
        .unwrap()
    };
    let unit = create();
    let open = |slot, rights, receive| {
        provider.routes().open(
            &issuer,
            slot,
            records,
            RouteTarget {
                unit,
                cage: &target,
                receive,
                rights,
            },
            Fast,
        )
    };
    let install_pair = |slot, rights, receive| {
        let publication = open(slot, rights, receive).unwrap();
        let handles = target.receipts().initial_result(receive).unwrap().unwrap();
        let words = [
            target.expose_handle(handles.as_slice()[0]).unwrap().word(),
            target.expose_handle(handles.as_slice()[1]).unwrap().word(),
        ];
        target.receipts().forget(receive).unwrap();
        (publication, handles, words)
    };
    let initial = target.reserve_initial(2).unwrap();
    let (full, full_handles, [route, receipt]) = install_pair(&FULL, ReceiptRights::FULL, initial);

    // With only one free position the pair cannot be reserved. A one-slot
    // consent must not publish just the Route or consume its ordinal.
    let partial = target.reserve_initial(1).unwrap();
    assert_eq!(target.reserve_initial(2), Err(cage::Error::Capacity));
    assert!(matches!(
        open(&STATUS, ReceiptRights::STATUS, partial),
        Err(request::Error::Cage(cage::Error::TypeMismatch))
    ));
    let receipts = target.receipts();
    assert_eq!(receipts.initial_result(partial), Ok(None));
    assert_eq!(receipts.cancel(partial), Ok(cage::Cancel::Cancelled));
    receipts.forget(partial).unwrap();

    // A valid pair reservation survives a collision at the provider's slot.
    // Retry the exact reservation on a free slot, without skipping an ordinal.
    let pending = target.reserve_initial(2).unwrap();
    assert!(matches!(
        open(&FULL, ReceiptRights::STATUS, pending),
        Err(request::Error::Cage(cage::Error::Installed))
    ));
    assert_eq!(target.receipts().initial_result(pending), Ok(None));
    let (status, status_handles, [limited_route, limited_receipt]) =
        install_pair(&STATUS, ReceiptRights::STATUS, pending);
    let [low, high] = full.id().words();
    let [limited_low, limited_high] = status.id().words();
    assert_eq!([limited_low, limited_high], [low + 1, high]);
    let cases = |rows: &[[u64; 7]], yielding: bool| {
        // This fixed-local fixture updates its physical page only after
        // the previous occupancy actually left. User has a read-only leaf.
        let words = ROUTES.0.get().cast::<u64>();
        unsafe {
            words.write(ROUTE_CASES + 24);
            words.add(1).write(rows.len() as u64);
            words.add(2).write(u64::from(yielding));
            words
                .add(3)
                .cast::<[u64; 7]>()
                .copy_from_nonoverlapping(rows.as_ptr(), rows.len());
        }
    };
    let dispatch = |unit| {
        let occupied = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
    };
    let finish = |unit| {
        ending::finish_end(&execution.units, &execution.room, unit).unwrap();
        assert_eq!(
            execution.units.reap(unit),
            Ok(End::Returned { value: 0x723 })
        );
    };
    let source = CageSource::from_owner(&target);
    cases(
        &[
            [receipt, route, 7, 0, 0, low, high],
            [receipt, route, 7, 1, 0, low, high],
            [receipt, route, 1, 1, 2, 0, 0],
            [
                limited_receipt,
                limited_route,
                1,
                0,
                0,
                limited_low,
                limited_high,
            ],
            [limited_receipt, limited_route, 3, 0, 3, 0, 0],
            [limited_receipt, limited_route, 5, 0, 3, 0, 0],
            [limited_receipt, limited_route, 7, 0, 3, 0, 0],
            [limited_receipt, route, 1, 0, 3, 0, 0],
            [receipt, limited_route, 1, 0, 3, 0, 0],
            [receipt, limited_route, 7, 1, 3, 0, 0],
            [route, route, 1, 0, 3, 0, 0],
            [route, receipt, 1, 0, 3, 0, 0],
            [receipt, route, 7, 0, 0, low, high],
        ],
        true,
    );
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    dispatch(unit);
    full.shut(Fast).unwrap();
    status.receipt_revoker.revoke().unwrap();
    cases(
        &[
            [receipt, route, 7, 0, 0, low, high],
            [receipt, route, 7, 1, 3, 0, 0],
            [limited_receipt, limited_route, 1, 0, 3, 0, 0],
        ],
        false,
    );
    dispatch(unit);
    finish(unit);

    source.release(status_handles.as_slice()[1], Fast).unwrap();
    let replacement = create();
    assert_ne!(replacement, unit);
    cases(
        &[
            [receipt, route, 1, 0, 3, 0, 0],
            [limited_receipt, limited_route, 1, 0, 4, 0, 0],
        ],
        false,
    );
    admission::submit(&execution.units, &execution.room, replacement).unwrap();
    dispatch(replacement);
    finish(replacement);

    for handle in full_handles.as_slice() {
        source.release(*handle, Fast).unwrap();
    }
    source.release(status_handles.as_slice()[0], Fast).unwrap();
    for access in [full, status] {
        access.revoke(Fast).unwrap();
        assert!((0..16).any(|_| access.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        let mut reclaimed = 0;
        for _ in 0..16 {
            match access.discover_root(records, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(root) => {
                    root.reclaim(Fast).unwrap();
                    reclaimed += 1;
                }
                RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        assert_eq!(reclaimed, 2);
        access.retire(Fast).unwrap();
    }
    for cage in [&issuer, &target] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS exact Provider pair, status-only, Shut, revoked, stale, and reused Unit Identify\n",
    );
}

#[inline(never)]
pub(super) fn check_submit(
    execution: &'static guest::execution::Resident,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
    supplies: (
        &'static super::PendPool<super::RouteGrant>,
        &'static super::PendPool<super::UnitPermit>,
    ),
) {
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use limen_treaty::control::{FORGET, RECALL, REQUEST};
    use {
        limen_server::{
            basis::{
                cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
                pend::{HoldingSlot, RecordCursor, RecordDiscovery, RootSupply},
                room,
                unit::{End, Lifecycle, UnitCustody, UnitPermit, UnitRights},
            },
            cross::{
                admission,
                continuation::ending,
                founding::{create_user_local, create_with_context_permit},
                holding::{CageSource, unit::transfer_permit_to_cage},
                occupancy::{entry, leave},
            },
            units::{
                execution::ExecutionProvider,
                request::{DispatchError, ReceiptRights, RouteSlot, RouteTarget},
            },
        },
        metal::processor::treaty::user::Image,
    };

    static RAN: AtomicUsize = AtomicUsize::new(0);
    fn task(_: &mut Current) -> u64 {
        assert_eq!(RAN.fetch_add(1, Relaxed), 0);
        0x761
    }

    static ISSUER: CageStorage = CageStorage::new();
    static CONSUMER: CageStorage = CageStorage::new();
    static SUBJECTS: CageStorage = CageStorage::new();
    static SUBJECT: ObjectSlot<UnitCustody> = ObjectSlot::new();
    static ROUTE: RouteSlot = RouteSlot::new();
    static STATUS_ROUTE: RouteSlot = RouteSlot::new();
    static SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static INSPECT: HoldingSlot<UnitPermit> = HoldingSlot::new();

    let issuer = ISSUER.create().unwrap();
    let consumer = CONSUMER.create().unwrap();
    let subjects = SUBJECTS.create().unwrap();
    let (route_records, subject_records) = supplies;
    let image = Image {
        entry: user_address(&raw const limen_user_submit_start),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let caller = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            consumer.reference(),
        )
    }
    .unwrap();
    let original =
        unsafe { create_with_context_permit(&execution.units, task, binding, permit, None) }
            .unwrap();
    let subject = execution
        .units
        .publish_in(original, subjects.directory(), &SUBJECT, Fast)
        .unwrap();
    let provider = ExecutionProvider::new(&execution.units).unwrap();
    let receive = consumer.reserve_initial(2).unwrap();
    let route = provider
        .routes()
        .open(
            &issuer,
            &ROUTE,
            route_records,
            RouteTarget {
                unit: caller,
                cage: &consumer,
                receive,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let handles = consumer
        .receipts()
        .initial_result(receive)
        .unwrap()
        .unwrap();
    consumer.receipts().forget(receive).unwrap();
    let route_word = consumer
        .expose_handle(handles.as_slice()[0])
        .unwrap()
        .word();
    let receipt = consumer
        .expose_handle(handles.as_slice()[1])
        .unwrap()
        .word();
    let install = |rights, storage| {
        let (permit, _) = subject
            .issue_permit(
                &execution.units,
                rights,
                RootSupply::new(subject_records, storage),
                Fast,
            )
            .unwrap();
        let position = consumer.reserve().unwrap();
        let handle =
            transfer_permit_to_cage(&execution.units, permit, &consumer, position, Fast).unwrap();
        consumer.receipts().forget(position).unwrap();
        (handle, consumer.expose_handle(handle).unwrap().word())
    };
    let (submit_handle, submit) = install(UnitRights::SUBMIT, &SUBMIT);
    let (inspect_handle, inspect) = install(UnitRights::INSPECT, &INSPECT);
    // Creation has already committed. A rejected Submit cannot consume
    // the original management grant or make the caller create a new Unit.
    use limen_server::cross::inspection::{Inspection, inspect_with_permit};
    let management = (CageSource::from_owner(&consumer), inspect_handle);
    assert_eq!(
        admission::submit_with_permit(&execution.units, &execution.room, management, Fast),
        Err(admission::Error::Denied)
    );
    assert_eq!(
        inspect_with_permit(&execution.units, management, Fast),
        Ok(Inspection::Live)
    );
    assert_eq!(execution.units.lifecycle(original), Ok(Lifecycle::Living));
    assert_eq!(RAN.load(Relaxed), 0);
    const DONE: u64 = 4 << 16;
    const FORGOTTEN: u64 = 6 << 16;
    const BUFFER_REQUEST: u64 = REQUEST | (1 << 32);
    const BUFFER_RECALL: u64 = RECALL | (1 << 32);
    let [low, high] = route.id().words();
    let alias = USER_STACK.0.get().addr() as u64 + 64;
    let cases = [
        [REQUEST, route_word, 0, 4, submit, 0, 0, 9, 0, 0],
        [REQUEST, route_word, 2, 4, submit, 0, 0, 9, 0, 0],
        [REQUEST, route_word, 1, 4, 0, 0, 0, 2, 0, 0],
        [REQUEST, route_word, 1, 4, submit, 0, 0, DONE, 0, 0],
        // Replaying with the inspect-only handle cannot replace a successful Submit.
        [REQUEST, route_word, 1, 4, inspect, 0, 0, 8, 0, 0],
        [REQUEST, route_word, 1, 0, 0, 5, 9, 8, 0, 0],
        [REQUEST, route_word, 2, 4, submit, 0, 0, 5, 0, 0],
        [RECALL, receipt, 1, 0, 0, 0, 0, DONE, 0, 0],
        [RECALL, receipt, 1, 1, 0, 0, 0, DONE, 0, 0],
        [FORGET, receipt, 1, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [RECALL, receipt, 1, 0, 0, 0, 0, 7, 0, 0],
        [REQUEST, route_word, 1, 0, 0, 5, 9, 7, 0, 0],
        [REQUEST, route_word, 2, 4, inspect, 0, 0, 3 << 16, 2, 0],
        // Nor can the real submit authority repair an already rejected request.
        [REQUEST, route_word, 2, 4, submit, 0, 0, 8, 0, 0],
        [RECALL, receipt, 2, 0, 0, 0, 0, 3 << 16, 2, 0],
        [FORGET, receipt, 2, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [RECALL, receipt, 0, 2, route_word, 7, 1, 0, low, high],
        [
            BUFFER_REQUEST,
            route_word,
            3,
            BOOT_INPUT + 8,
            16,
            BOOT_OUTPUT,
            40,
            10,
            0,
            0,
        ],
        [RECALL, receipt, 3, 0, 0, 0, 0, 9, 0, 0],
        [
            BUFFER_REQUEST,
            route_word,
            3,
            BOOT_INPUT,
            16,
            BOOT_OUTPUT,
            16,
            DONE | 11,
            40,
            0,
        ],
        [BUFFER_REQUEST, route_word, 3, u64::MAX, 3, 1, 5, 8, 0, 0],
        [RECALL, receipt, 3, 0, 0, 0, 0, DONE | 11, 40, 0],
        [BUFFER_RECALL, receipt, 3, 0, alias, 40, 0, DONE | 10, 0, 0],
        [
            BUFFER_RECALL,
            receipt,
            3,
            0,
            BOOT_OUTPUT,
            40,
            0,
            DONE,
            40,
            0,
        ],
        [FORGET, receipt, 3, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [BUFFER_RECALL, receipt, 3, 0, BOOT_OUTPUT, 40, 0, 7, 0, 0],
        [BUFFER_REQUEST, route_word, 3, u64::MAX, 3, 1, 5, 7, 0, 0],
        [
            BUFFER_REQUEST,
            route_word,
            4,
            BOOT_INPUT,
            16,
            BOOT_OUTPUT,
            40,
            DONE,
            40,
            0,
        ],
        [
            BUFFER_RECALL,
            receipt,
            4,
            1,
            BOOT_OUTPUT,
            40,
            0,
            DONE,
            40,
            0,
        ],
        [FORGET, receipt, 4, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [REQUEST, route_word, 5, 4, submit, 0, 0, 3 << 16, 2, 0],
        [RECALL, receipt, 5, 0, 0, 0, 0, 3, 0, 0],
    ];
    let table = |cases: &[[u64; 10]], expected: [u64; 5]| {
        assert!(56 + cases.len() as u64 * 80 <= BOOT_INPUT - ROUTE_CASES);
        let words = ROUTES.0.get().cast::<u64>();
        unsafe {
            words.write(ROUTE_CASES + 56);
            words.add(1).write(cases.len() as u64);
            words.add(2).cast::<[u64; 5]>().write(expected);
            words
                .add(7)
                .cast::<[u64; 10]>()
                .copy_from_nonoverlapping(cases.as_ptr(), cases.len());
        }
    };
    table(&cases, [low, high, 4097, 1 << 16, 1]);
    let depart = |unit| {
        let occupied = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        occupied
    };
    let vacate = |occupied| {
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap()
    };
    let service = || provider.service_call(&route, &execution.room, &execution.dispatchers);
    admission::submit(&execution.units, &execution.room, caller).unwrap();
    let first = depart(caller);
    assert_eq!(RAN.load(Relaxed), 0);
    assert_eq!(service(), Err(DispatchError::Room(room::Error::Busy)));
    vacate(first);
    assert_eq!(
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    let commit = || provider.commit_call(&route, &execution.room, &execution.dispatchers);
    let recover = || provider.recover_call(&route, &execution.room, &execution.dispatchers);
    // Another provider on the same pool cannot commit or recover this request.
    let other = ExecutionProvider::new(&execution.units).unwrap();
    let refused = Err(DispatchError::Route(
        limen_server::units::request::Error::Denied,
    ));
    assert_eq!(
        other.commit_call(&route, &execution.room, &execution.dispatchers),
        refused
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(commit(), Ok(true));
    assert_eq!(
        other.recover_call(&route, &execution.room, &execution.dispatchers),
        refused
    );
    assert_eq!(commit(), Ok(false));

    // Submit is already effective while the original caller remains parked.
    vacate(depart(original));
    assert_eq!(RAN.load(Relaxed), 1);
    ending::finish_end(&execution.units, &execution.room, original).unwrap();
    assert_eq!(
        execution.units.lifecycle(original),
        Ok(Lifecycle::Ended(End::Returned { value: 0x761 }))
    );

    assert_eq!(
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    let second = depart(caller);
    assert_ne!(first, second);
    vacate(second);
    // A late withdrawal for the previous return cannot detach this Park.
    assert_eq!(
        provider
            .routes()
            .withdraw_call(&route, &execution.room, first),
        Err(DispatchError::Room(room::Error::Gone))
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(commit(), Ok(true));
    assert_eq!(commit(), Ok(false));
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    assert_eq!(service(), Ok(false));

    let third = depart(caller);
    assert_ne!(third, second);
    vacate(third);
    assert_eq!(service(), Ok(true));
    assert_eq!(service(), Ok(false));

    let fourth = depart(caller);
    assert_ne!(fourth, third);
    vacate(fourth);
    assert_eq!(service(), Ok(true));
    assert_eq!(service(), Ok(false));

    let fifth = depart(caller);
    assert_ne!(fifth, fourth);
    vacate(fifth);
    route.revoke(Fast).unwrap();
    assert!((0..16).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
    assert_eq!(
        route.retire(Fast),
        Err(limen_server::units::request::Error::Cage(
            limen_server::basis::cage::Error::Pending
        ))
    );
    assert_eq!(service(), Ok(true));
    assert_eq!(service(), Ok(false));
    vacate(depart(caller));
    assert_eq!(RAN.load(Relaxed), 1);
    ending::finish_end(&execution.units, &execution.room, caller).unwrap();
    assert_eq!(
        execution.units.reap(caller),
        Ok(End::Returned { value: 0x759 })
    );

    let source = CageSource::from_owner(&consumer);
    for handle in handles
        .as_slice()
        .iter()
        .copied()
        .chain([submit_handle, inspect_handle])
    {
        source.release(handle, Fast).unwrap();
    }
    assert_eq!(
        subject.reap(&execution.units, Fast),
        Ok(End::Returned { value: 0x761 })
    );
    subject.publication().revoke(Fast).unwrap();
    assert!(
        (0..16).any(|_| subject.publication().advance(Fast).unwrap() == ObjectProgress::Detached)
    );
    let mut cursor = RecordCursor::default();
    let mut retired = 0;
    for _ in 0..16 {
        match subject
            .publication()
            .discover_root(subject_records, &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(root) => {
                root.reclaim(Fast).unwrap();
                retired += 1;
            }
            RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    assert_eq!(retired, 2);
    let returned = SUBJECT.returned().unwrap().unwrap();
    assert_eq!(returned.take().unwrap().unit(), original);
    returned.retire(Fast).unwrap();

    let retire = |access: &limen_server::units::request::RouteAccess| {
        let mut cursor = RecordCursor::default();
        let mut retired = 0;
        for _ in 0..16 {
            match access
                .discover_root(route_records, &mut cursor, 64)
                .unwrap()
            {
                RecordDiscovery::Found(root) => {
                    root.reclaim(Fast).unwrap();
                    retired += 1;
                }
                RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        assert_eq!(retired, 2);
        access.retire(Fast).unwrap();
    };
    retire(&route);

    // Exercise the restricted Receipt on a separately published User
    // binding without increasing the original Cage's four prepaid slots.
    let observer = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            consumer.reference(),
        )
    }
    .unwrap();
    let status_receive = consumer.reserve_initial(2).unwrap();
    let status = provider
        .routes()
        .open(
            &issuer,
            &STATUS_ROUTE,
            route_records,
            RouteTarget {
                unit: observer,
                cage: &consumer,
                receive: status_receive,
                rights: ReceiptRights::STATUS,
            },
            Fast,
        )
        .unwrap();
    let status_handles = consumer
        .receipts()
        .initial_result(status_receive)
        .unwrap()
        .unwrap();
    consumer.receipts().forget(status_receive).unwrap();
    let status_route = consumer
        .expose_handle(status_handles.as_slice()[0])
        .unwrap()
        .word();
    let status_receipt = consumer
        .expose_handle(status_handles.as_slice()[1])
        .unwrap()
        .word();
    table(
        &[
            [RECALL, status_receipt, 0, 2, status_route, 7, 1, 3, 0, 0],
            [
                BUFFER_REQUEST,
                status_route,
                1,
                BOOT_INPUT,
                16,
                0,
                0,
                DONE | 11,
                40,
                0,
            ],
            [BUFFER_RECALL, status_receipt, 1, 0, 0, 0, 0, DONE, 0, 0],
            [
                BUFFER_RECALL,
                status_receipt,
                1,
                0,
                BOOT_OUTPUT,
                40,
                0,
                2,
                0,
                0,
            ],
            [RECALL, status_receipt, 1, 0, 0, 0, 0, DONE, 0, 0],
            [FORGET, status_receipt, 1, 0, 0, 0, 0, 3, 0, 0],
        ],
        [0; 5],
    );
    admission::submit(&execution.units, &execution.room, observer).unwrap();
    let observing = depart(observer);
    vacate(observing);
    assert_eq!(
        provider.service_call(&status, &execution.room, &execution.dispatchers),
        Ok(true)
    );
    assert_eq!(
        provider.service_call(&status, &execution.room, &execution.dispatchers),
        Ok(false)
    );
    let resumed = depart(observer);
    assert_ne!(resumed, observing);
    vacate(resumed);
    ending::finish_end(&execution.units, &execution.room, observer).unwrap();
    assert_eq!(
        execution.units.reap(observer),
        Ok(End::Returned { value: 0x759 })
    );
    for handle in status_handles.as_slice() {
        source.release(*handle, Fast).unwrap();
    }
    status.revoke(Fast).unwrap();
    assert!((0..16).any(|_| status.advance(Fast).unwrap() == ObjectProgress::Detached));
    retire(&status);
    for cage in [&consumer, &issuer, &subjects] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS routed User Submit: real Call leave, one admitted Unit, replay, Recall, Forget and detached return\n",
    );
    write(
        "PASS routed User InspectRoute: exact U-mode result, size, address, retained Recall, status-only, replay and Forget\n",
    );
}

fn set_case_table(address: u64, cases: &[[u64; 10]], limit: u64) {
    assert!(56 + cases.len() as u64 * 80 <= limit - address);
    let offset = ((address - ROUTE_CASES) / 8) as usize;
    unsafe {
        let words = ROUTES.0.get().cast::<u64>().add(offset);
        words.write(address + 56);
        words.add(1).write(cases.len() as u64);
        words
            .add(7)
            .cast::<[u64; 10]>()
            .copy_from_nonoverlapping(cases.as_ptr(), cases.len());
    }
}

#[path = "user_interrupt.rs"]
pub(super) mod interrupt_call;

#[path = "user_copy.rs"]
pub(super) mod copy_wait;

#[path = "user_sign.rs"]
pub(super) mod sign_call;

#[inline(never)]
pub(super) fn check_recall_wait(
    execution: &'static guest::execution::Resident,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
    records: &'static super::PendPool<super::RouteGrant>,
) {
    use limen_treaty::control::{FORGET, RECALL, REQUEST};
    use {
        limen_server::{
            basis::{
                cage::{CageStorage, CloseProgress, ObjectProgress},
                pend::{RecordCursor, RecordDiscovery},
                room,
                unit::End,
            },
            cross::{
                admission,
                continuation::ending,
                founding::create_user_local,
                holding::CageSource,
                occupancy::{entry, leave},
            },
            units::{
                execution::ExecutionProvider,
                request::{DispatchError, ReceiptRights, RouteSlot, RouteTarget},
            },
        },
        metal::processor::treaty::user::Image,
    };
    static ISSUER: CageStorage = CageStorage::new();
    static CALLER: CageStorage = CageStorage::new();
    static OBSERVER: CageStorage = CageStorage::new();
    static ROUTE: RouteSlot = RouteSlot::new();

    let issuer = ISSUER.create().unwrap();
    let caller = CALLER.create().unwrap();
    let observer = OBSERVER.create().unwrap();
    let image = Image {
        entry: user_address(&raw const limen_user_submit_start),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let requestor = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            caller.reference(),
        )
    }
    .unwrap();
    let watcher = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(Image {
                stack: (OBSERVER_STACK + PAGE) as usize,
                writable_stack: (OBSERVER_STACK as usize, (OBSERVER_STACK + PAGE) as usize),
                arguments: OBSERVER_CASES as usize,
                ..image
            }),
            binding,
            permit,
            observer.reference(),
        )
    }
    .unwrap();
    let provider = ExecutionProvider::new(&execution.units).unwrap();
    let receive = caller.reserve_initial(2).unwrap();
    let watch = observer.reserve_initial(1).unwrap();
    let (route, revoke) = provider
        .routes()
        .open_with_observer(
            &issuer,
            &ROUTE,
            records,
            RouteTarget {
                unit: requestor,
                cage: &caller,
                receive,
                rights: ReceiptRights::FULL,
            },
            RouteTarget {
                unit: watcher,
                cage: &observer,
                receive: watch,
                rights: ReceiptRights::STATUS,
            },
            Fast,
        )
        .unwrap();

    let caller_slots = caller.receipts().initial_result(receive).unwrap().unwrap();
    let observer_slots = observer.receipts().initial_result(watch).unwrap().unwrap();
    caller.receipts().forget(receive).unwrap();
    observer.receipts().forget(watch).unwrap();
    let request = caller
        .expose_handle(caller_slots.as_slice()[0])
        .unwrap()
        .word();
    let receipt = caller
        .expose_handle(caller_slots.as_slice()[1])
        .unwrap()
        .word();
    let observation = observer
        .expose_handle(observer_slots.as_slice()[0])
        .unwrap()
        .word();
    const DONE: u64 = 4 << 16;
    const FORGOTTEN: u64 = 6 << 16;
    const BUFFER_REQUEST: u64 = REQUEST | (1 << 32);
    const BUFFER_RECALL: u64 = RECALL | (1 << 32);

    set_case_table(
        ROUTE_CASES,
        &[
            [
                BUFFER_REQUEST,
                request,
                1,
                BOOT_INPUT,
                16,
                0,
                0,
                DONE | 11,
                40,
                0,
            ],
            [FORGET, receipt, 1, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            [RECALL, receipt, 1, 0, 0, 0, 0, 7, 0, 0],
            [BUFFER_REQUEST, request, 2, BOOT_INPUT, 16, 0, 0, 5, 0, 0],
            [REQUEST, 0, 1, 1, 0, 0, 0, DONE, 0, 0],
            [BUFFER_REQUEST, request, 2, BOOT_INPUT, 16, 0, 0, 13, 0, 0],
            [RECALL, receipt, 2, 1, 0, 0, 0, DONE | 11, 40, 0],
            [FORGET, receipt, 2, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        ],
        OBSERVER_CASES,
    );
    set_case_table(
        OBSERVER_CASES,
        &[
            [RECALL, observation, 1, 0, 0, 0, 0, 1 << 16, 0, 0],
            [BUFFER_RECALL, observation, 1, 1, 0, 0, 0, DONE, 0, 0],
            [RECALL, observation, 2, 1, 0, 0, 0, 3, 0, 0],
        ],
        BOOT_INPUT,
    );

    let enter = || {
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
    };
    let depart = |unit| {
        let occupied = enter().unwrap().unwrap();
        assert_eq!(occupied.unit(), unit);
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
        occupied
    };
    let commit = || provider.commit_call(&route, &execution.room, &execution.dispatchers);
    let recover = || provider.recover_call(&route, &execution.room, &execution.dispatchers);
    admission::submit(&execution.units, &execution.room, requestor).unwrap();
    let first = depart(requestor);
    admission::submit(&execution.units, &execution.room, watcher).unwrap();
    let observation_park = depart(watcher);
    assert_ne!(first, observation_park);
    assert_eq!(
        execution.units.lifecycle(watcher),
        Ok(limen_server::basis::unit::Lifecycle::Living)
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(enter(), Ok(None));
    assert_eq!(commit(), Ok(true));
    assert_eq!(commit(), Ok(false));
    assert_eq!(recover(), Ok(true));
    // The caller forgets before the observer acquires its already reserved result.
    depart(requestor);
    assert_eq!(commit(), Ok(false));
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    let second = depart(requestor);
    assert_ne!(first, second);

    let revoked = depart(watcher);
    assert_ne!(observation_park, revoked);
    revoke.revoke().unwrap();
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    depart(watcher);
    ending::finish_end(&execution.units, &execution.room, watcher).unwrap();
    assert_eq!(
        execution.units.reap(watcher),
        Ok(End::Returned { value: 0x759 })
    );
    provider
        .routes()
        .withdraw_call(&route, &execution.room, second)
        .unwrap();
    assert_eq!(
        provider
            .routes()
            .withdraw_call(&route, &execution.room, second),
        Err(DispatchError::Room(room::Error::Gone))
    );
    assert_eq!(commit(), Ok(true));
    assert_eq!(recover(), Ok(false));
    admission::submit(&execution.units, &execution.room, requestor).unwrap();
    depart(requestor);
    ending::finish_end(&execution.units, &execution.room, requestor).unwrap();
    assert_eq!(
        execution.units.reap(requestor),
        Ok(End::Returned { value: 0x759 })
    );

    for (cage, handles) in [(&caller, caller_slots), (&observer, observer_slots)] {
        let source = CageSource::from_owner(cage);
        for handle in handles.as_slice() {
            source.release(*handle, Fast).unwrap();
        }
    }
    route.revoke(Fast).unwrap();
    assert!((0..16).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
    let mut cursor = RecordCursor::default();
    for _ in 0..3 {
        let RecordDiscovery::Found(root) = route.discover_root(records, &mut cursor, 64).unwrap()
        else {
            panic!("missing original route root");
        };
        root.reclaim(Fast).unwrap();
    }
    route.retire(Fast).unwrap();
    for cage in [&caller, &observer, &issuer] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS Recall Wait: independent User Park, shared result after Forget, and revoked observation settled\n",
    );
}

pub(super) fn configure_pageable_calls(route: u64, receipt: u64, id: [u64; 2]) {
    use limen_treaty::control::{FORGET, RECALL, REQUEST};
    const DONE: u64 = 4 << 16;
    const REQUEST_BUFFER: u64 = REQUEST | (1 << 32);
    const RECALL_BUFFER: u64 = RECALL | (1 << 32);
    const ADDRESS: u64 = 10;
    // The next page contains the fixed route table, outside the recovery
    // View. Neither refusal may publish or consume the first sequence.
    const LAST_WORD: u64 = ROUTE_CASES - 8;
    let cases = [
        [
            REQUEST_BUFFER,
            route,
            1,
            LAST_WORD,
            16,
            PAGEABLE_OUTPUT,
            40,
            ADDRESS,
            0,
            0,
        ],
        [
            REQUEST_BUFFER,
            route,
            1,
            PAGEABLE_INPUT,
            16,
            LAST_WORD,
            40,
            ADDRESS,
            0,
            0,
        ],
        [
            REQUEST_BUFFER,
            route,
            1,
            PAGEABLE_INPUT,
            16,
            PAGEABLE_OUTPUT,
            40,
            DONE,
            40,
            0,
        ],
        // Exactly one word fits at the end of the View. Recall must report
        // the required size without overwriting the pager's tail sentinel.
        [
            RECALL_BUFFER,
            receipt,
            1,
            1,
            LAST_WORD,
            8,
            0,
            DONE | 11,
            40,
            0,
        ],
        [FORGET, receipt, 1, 0, 0, 0, 0, 6 << 16, 0, 0],
        [
            REQUEST_BUFFER,
            route,
            2,
            PAGEABLE_INPUT,
            16,
            PAGEABLE_OUTPUT,
            40,
            DONE | 10,
            0,
            0,
        ],
        [
            RECALL_BUFFER,
            receipt,
            2,
            1,
            PAGEABLE_OUTPUT,
            40,
            0,
            DONE,
            40,
            0,
        ],
        [FORGET, receipt, 2, 0, 0, 0, 0, 6 << 16, 0, 0],
    ];
    let words = ROUTES.0.get().cast::<u64>();
    let [low, high] = id;
    unsafe {
        words.write(ROUTE_CASES + 56);
        words.add(1).write(cases.len() as u64);
        words
            .add(2)
            .cast::<[u64; 5]>()
            .write([low, high, 4097, 1 << 16, 1]);
        words.add(7).cast::<[[u64; 10]; _]>().write(cases);
    }
}

pub(super) fn pageable_call_entry() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_user_pageable_call),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    }
}

pub(super) fn user_wait(ready: bool) {
    let flag = ROUTES.0.get().cast::<u64>();
    unsafe { flag.write_volatile(u64::from(ready)) };
}

pub(super) fn wait_code() -> core::ops::Range<usize> {
    user_address(&raw const limen_user_timer_wait)..user_address(&raw const limen_user_timer_done)
}

pub(super) fn prepare_wait(trap: &'static RuntimeTrap, root: Context) -> UserContinuation {
    unsafe {
        trap.prepare_user(
            UserMemory {
                root,
                executable: TEXT as usize..(TEXT + PAGE) as usize,
                stack: STACK as usize..TOP,
            },
            UserStart {
                entry: user_address(&raw const limen_user_timer_start),
                stack: TOP,
                arguments: [ROUTE_CASES as usize, 0],
            },
        )
        .unwrap()
    }
}

pub(super) fn published_plic_image() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_published_plic),
        ..pager_image()
    }
}

pub(super) fn published_plic_waits() -> [core::ops::Range<usize>; 2] {
    [
        user_address(&raw const limen_published_plic_wait_first)
            ..user_address(&raw const limen_published_plic_wait_first_end),
        user_address(&raw const limen_published_plic_wait_second)
            ..user_address(&raw const limen_published_plic_wait_second_end),
    ]
}

pub(super) fn published_plic_phase() -> &'static core::sync::atomic::AtomicU64 {
    unsafe { core::sync::atomic::AtomicU64::from_ptr(USER_STACK.0.get().cast::<u64>().add(2)) }
}

pub(super) fn funded_peer_image() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_peer_funded_user),
        ..pager_image()
    }
}

pub(super) fn published_doorbell_image() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_published_doorbell),
        ..pager_image()
    }
}

pub(super) fn published_doorbell_waits() -> [core::ops::Range<usize>; 2] {
    [
        user_address(&raw const limen_published_doorbell_wait_first)
            ..user_address(&raw const limen_published_doorbell_wait_first_end),
        user_address(&raw const limen_published_doorbell_wait_second)
            ..user_address(&raw const limen_published_doorbell_wait_second_end),
    ]
}

// Independent of the first stack word reserved for the controlled IPI.
pub(super) fn published_doorbell_phase() -> &'static core::sync::atomic::AtomicU64 {
    unsafe { core::sync::atomic::AtomicU64::from_ptr(USER_STACK.0.get().cast::<u64>().add(1)) }
}

pub(super) fn published_timer_image() -> metal::processor::treaty::user::Image {
    metal::processor::treaty::user::Image {
        entry: user_address(&raw const limen_published_timed),
        ..pager_image()
    }
}

pub(super) fn published_timer_waits() -> [core::ops::Range<usize>; 2] {
    [
        user_address(&raw const limen_published_wait_first)
            ..user_address(&raw const limen_published_wait_first_end),
        user_address(&raw const limen_published_wait_second)
            ..user_address(&raw const limen_published_wait_second_end),
    ]
}

#[inline(never)]
pub(super) fn check_timer(
    current: &Current,
    trap: &'static RuntimeTrap,
    clock: &metal::chrono::treaty::Clock,
    timer: &mut metal_riscv64::interrupt::timer::Timer<'_>,
) {
    use core::time::Duration;
    use {
        metal::processor::treaty::{UserTimedReturn, UserTimerError},
        metal_riscv64::interrupt::timer::State,
    };

    let occupied = current.occupancy().unwrap();
    let root = Context::current().unwrap();
    assert_eq!(clock.processor(), occupied.processor());
    assert_eq!(timer.state(), State::Idle);
    let waits = wait_code();
    user_wait(false);
    let prepare = || prepare_wait(trap, root);
    let rejected = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user_until(prepare(), timer, clock.deadline(0))
        })
        .unwrap();
    assert!(matches!(rejected, Err(UserTimerError::Timer(_))));
    assert_eq!(timer.state(), State::Idle);

    let initial = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user(prepare())
        })
        .unwrap()
        .ok()
        .unwrap();
    let start = waits.start;
    assert_eq!(
        (initial.report().cause, initial.report().pc),
        (8, start - 4)
    );
    let original = initial.after_call().ok().unwrap();
    let before = clock.sample().unwrap();
    let deadline = before.after(Duration::from_millis(20)).unwrap();
    let captured = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user_until(original, timer, deadline)
        })
        .unwrap()
        .ok()
        .unwrap();
    let report = captured.report();
    assert_eq!(report.cause, (1 << (usize::BITS - 1)) | 5);
    assert!(waits.contains(&report.pc));
    assert_eq!((report.stack, report.tp, report.gp), (TOP, 0x25, 0x37));
    assert_eq!(report.arguments, [ROUTE_CASES as usize, 0]);
    assert_eq!(current.occupancy(), Ok(occupied));
    let accepted = match captured.settle().ok().unwrap() {
        UserTimedReturn::Timer(accepted) => accepted,
        UserTimedReturn::Trap(_) => panic!("actual timer was not accepted"),
    };
    assert_eq!(accepted.report(), report);
    assert!(accepted.comparison() > before.count());
    assert!(clock.sample().unwrap().count() >= accepted.comparison());
    assert_eq!(timer.state(), State::Idle);
    assert!(!timer.pending().unwrap());

    user_wait(true);
    let deadline = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(1))
        .unwrap();
    let returned = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user_until(accepted.resume().unwrap(), timer, deadline)
        })
        .unwrap()
        .ok()
        .unwrap();
    let captured = match returned.settle().ok().unwrap() {
        UserTimedReturn::Trap(capture) => capture,
        UserTimedReturn::Timer(_) => panic!("earlier real ECALL is not a timer"),
    };
    let final_report = captured.report();
    assert_eq!((final_report.cause, final_report.arguments[0]), (8, 0x725));
    assert_eq!(
        (final_report.stack, final_report.tp, final_report.gp),
        (TOP, 0x25, 0x37)
    );
    assert_eq!(timer.state(), State::Idle);
    assert!(!timer.pending().unwrap());
    assert_eq!(current.occupancy(), Ok(occupied));
    assert_eq!(Context::current(), Some(root));
    write(
        "PASS actual User Sstc capture, original comparator drained and exact occupied frame resumed\n",
    );
}

// The fixture reserves the bottom word of the existing RW User stack. No
// argument/read-only route page is modified to publish an IRQ rendezvous.
pub(super) fn ipi_phase() -> &'static core::sync::atomic::AtomicU64 {
    unsafe { core::sync::atomic::AtomicU64::from_ptr(USER_STACK.0.get().cast::<u64>()) }
}

#[inline(never)]
pub(super) fn check_ipi(current: &Current, trap: &'static RuntimeTrap) {
    use core::sync::atomic::Ordering::{Acquire, Release};
    use metal::{
        interrupt::riscv64::internal::ipi::Receiver,
        processor::treaty::{UserIpiError, UserIpiReturn},
    };

    let occupied = current.occupancy().unwrap();
    let root = Context::current().unwrap();
    let mut receiver = unsafe { Receiver::admit(occupied.processor()).unwrap() };
    let phase = ipi_phase();
    assert_eq!(phase.load(Acquire), 0);
    let address = STACK as usize;
    let prepare = || unsafe {
        trap.prepare_user(
            UserMemory {
                root,
                executable: TEXT as usize..(TEXT + PAGE) as usize,
                stack: STACK as usize..TOP,
            },
            UserStart {
                entry: user_address(&raw const limen_user_ipi_start),
                stack: TOP,
                arguments: [address, 0],
            },
        )
        .unwrap()
    };

    let entered = current
        .enter_user_step(current.user_step().unwrap(), || {
            let prepared = prepare();
            unsafe { trap.enter_user_for_ipi(prepared, &mut receiver) }
        })
        .unwrap()
        .ok()
        .unwrap();
    let initial = match entered.settle().ok().unwrap() {
        UserIpiReturn::Trap(capture) => capture,
        UserIpiReturn::Software(_) => panic!("ECALL before any publication isn't a doorbell"),
    };
    let start = user_address(&raw const limen_user_ipi_post);
    let wait = user_address(&raw const limen_user_ipi_wait);
    let stop = user_address(&raw const limen_user_ipi_done);
    assert_eq!(
        (initial.report().cause, initial.report().pc),
        (8, start - 4)
    );
    assert!(!receiver.pending().unwrap());

    let original = initial.after_call().unwrap();
    let captured = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user_for_ipi(original, &mut receiver)
        })
        .unwrap()
        .ok()
        .unwrap();
    let report = captured.report();
    assert_eq!(report.cause, (1 << (usize::BITS - 1)) | 1);
    assert!((wait..stop).contains(&report.pc));
    assert_eq!((report.stack, report.tp, report.gp), (TOP, 0x25, 0x37));
    assert_eq!(report.arguments, [address, 0]);
    assert_eq!(phase.load(Acquire), 1);
    assert_eq!(current.occupancy(), Ok(occupied));
    let accepted = match captured.settle().ok().unwrap() {
        UserIpiReturn::Software(accepted) => accepted,
        UserIpiReturn::Trap(_) => panic!("real remote doorbell not accepted"),
    };
    assert_eq!(accepted.report(), report);
    assert!(!receiver.pending().unwrap());

    // Publish that phase one was received, then resume with all local
    // masks off. Another old/pending hint must not become a fresh receipt.
    phase.store(2, Release);
    let returned = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user(accepted.resume().unwrap())
        })
        .unwrap()
        .unwrap();
    let report = returned.report();
    assert_eq!((report.cause, report.arguments[0]), (8, 0x135));
    assert_eq!((report.stack, report.tp, report.gp), (TOP, 0x25, 0x37));

    super::smp::await_condition(|| receiver.pending().unwrap(), "second original doorbell");
    let rejected = current
        .enter_user_step(current.user_step().unwrap(), || {
            let prepared = prepare();
            unsafe { trap.enter_user_for_ipi(prepared, &mut receiver) }
        })
        .unwrap();
    let Err((unentered, UserIpiError::Source)) = rejected else {
        panic!("a pending old hint cannot open a new User receive window");
    };
    assert!(
        receiver.pending().unwrap(),
        "ordinary owner retains the old hint"
    );
    receiver.acknowledge().unwrap();
    unsafe { receiver.shut() }.unwrap();
    let replay = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user(unentered)
        })
        .unwrap()
        .unwrap();
    assert_eq!((replay.report().cause, replay.report().pc), (8, start - 4));
    assert_eq!(current.occupancy(), Ok(occupied));
    assert_eq!(Context::current(), Some(root));
    write(
        "PASS actual remote User SSIP, original receiver drained and exact occupied frame resumed
",
    );
}
