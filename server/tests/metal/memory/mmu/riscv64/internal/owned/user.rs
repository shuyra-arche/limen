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
pub(super) const BOOT_INPUT: u64 = ROUTE_CASES + 4000;
pub(super) const BOOT_OUTPUT: u64 = STACK + 64;
pub(super) const PAGEABLE_INPUT: u64 = 0x4000_7100;
pub(super) const PAGEABLE_OUTPUT: u64 = PAGEABLE_INPUT + 128;
const DYNAMIC: u64 = ARGUMENTS + PAGE;
pub(super) const ROUTE_CASES: u64 = 0x4000_8000;
pub(super) const OBSERVER_CASES: u64 = ROUTE_CASES + 3000;
pub(super) const OBSERVER_STACK: u64 = 0x4000_a000;
const DYNAMIC_WORD: u64 = 0x17b1_95aa_7941;
const START_BYTES: u64 = 88;
const APP_WORD: u64 = 0x4c69_6d65_6e;
const TOP: usize = (STACK + PAGE) as usize;

#[repr(C, align(4096))]
struct Stack(UnsafeCell<[u8; PAGE as usize]>);

// Each writable User page belongs to one live User. Read-only scripts
// are initialized through the supervisor alias before admission.
unsafe impl Sync for Stack {}

static SENDER_STACK: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));
static SENDER_BUFFER: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));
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
    static limen_user_edu: u8;
    static limen_user_edu_read: u8;
    static limen_user_edu_write: u8;
    static limen_user_edu_sent: u8;
    static limen_user_edu_done: u8;
    static limen_user_edu_probe: u8;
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
    static limen_user_delivery: u8;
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
    // Neither replay nor a busy successor may yield a second time.
    li a7, {request}
    mv a0, zero
    li a1, 1
    li a2, 1
    ecall
    li t0, {already_published}
    bne a0, t0, .Lbad_unit
    li a7, {request}
    mv a0, zero
    li a1, 2
    li a2, 1
    ecall
    li t0, {busy}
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
    // Forget ends observation but preserves the sequence watermark.
    li a7, {recall}
    mv a0, zero
    li a1, 1
    mv a2, zero
    ecall
    li t0, {expired}
    bne a0, t0, .Lbad_unit
    li a7, {request}
    mv a0, zero
    li a1, 3
    li a2, 1
    ecall
    li t0, {invalid_sequence}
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
    // The ten header words precede exactly the supplied input and expected
    // buffer words. s3 tracks the expected data across this ECALL.
    .globl limen_user_delivery
limen_user_delivery:
    ld s1, 0(a0)
    addi s0, a0, 8
.Ldelivery_case:
    addi s3, s0, 80
    li s2, 0
    ld t0, 0(s0)
    li t1, {delivery_request}
    beq t0, t1, .Ldelivery_register
    li t1, {delivery_buffer}
    bne t0, t1, .Ldelivery_recall
    // A duplicate sequence deliberately specifies no valid body.
    ld t2, 32(s0)
    beqz t2, .Ldelivery_ecall
    ld t1, 24(s0)
    add t2, s3, t2
.Ldelivery_input:
    ld t3, 0(s3)
    sd t3, 0(t1)
    addi s3, s3, 8
    addi t1, t1, 8
    bne s3, t2, .Ldelivery_input
    ld s2, 40(s0)
    j .Ldelivery_prepare
.Ldelivery_register:
    li t0, {pageable_input}
    li t1, 0x759
    sd t1, 0(t0)
    j .Ldelivery_ecall
.Ldelivery_recall:
    li t1, {delivery_recall}
    bne t0, t1, .Ldelivery_ecall
    ld s2, 32(s0)
.Ldelivery_prepare:
    mv t0, s2
    addi t1, t0, 152
    li t2, -1
.Ldelivery_clear:
    sd t2, 0(t0)
    addi t0, t0, 8
    bne t0, t1, .Ldelivery_clear
.Ldelivery_ecall:
    ld a7, 0(s0)
    ld a0, 8(s0)
    ld a1, 16(s0)
    ld a2, 24(s0)
    ld a3, 32(s0)
    ld a4, 40(s0)
    ld a5, 48(s0)
    ecall
    ld t0, 56(s0)
    li t1, -1
    beq t0, t1, .Ldelivery_outcome
    li t1, -2
    beq t0, t1, .Ldelivery_outcome
    bne a0, t0, .Lsubmit_bad_tag
    ld t0, 64(s0)
    bne a1, t0, .Lbad_unit
    ld t0, 72(s0)
    bne a2, t0, .Lbad_unit
    ld t0, 0(s0)
    mv s0, s3
    li t1, {delivery_request}
    bne t0, t1, .Ldelivery_buffer
    li t0, {pageable_output}
    sd a0, 0(t0)
    sd a1, 8(t0)
    sd a2, 16(t0)
.Ldelivery_buffer:
    beqz s2, .Ldelivery_next
    li t0, 0x4000b
    bne a0, t0, .Ldelivery_copied
    ld t0, 0(s2)
    li t1, -1
    bne t0, t1, .Lbad_unit
    j .Ldelivery_next
.Ldelivery_copied:
    beqz a1, .Ldelivery_next
    mv t0, s2
    add t1, t0, a1
.Ldelivery_words:
    ld t2, 0(t0)
    ld t3, 0(s0)
    bne t2, t3, .Lbad_unit
    addi t0, t0, 8
    addi s0, s0, 8
    bne t0, t1, .Ldelivery_words
.Ldelivery_next:
    addi s1, s1, -1
    bnez s1, .Ldelivery_case
    li a3, 0x759
    j .Lexit_unit
    // Only the final raced call may return its outcome through User exit.
.Ldelivery_outcome:
    li t0, 1
    bne s1, t0, .Lbad_unit
    bnez a2, .Lbad_unit
    li t0, 0x40000
    li t1, 8
    bne a0, t0, .Ldelivery_rejected
    // Only an Open returns two success words. Check both in User before
    // reporting publication through the same one-word exit code.
    ld t0, 56(s0)
    li t2, -1
    beq t0, t2, .Ldelivery_return
    li t0, 16
    bne a1, t0, .Lbad_unit
    ld t0, 0(s2)
    ld t1, 0(s3)
    bne t0, t1, .Lbad_unit
    ld t0, 8(s2)
    ld t1, 8(s3)
    bne t0, t1, .Lbad_unit
    ori a3, a0, 1
    j .Lexit_unit
.Ldelivery_rejected:
    li t0, 0x30000
    bne a0, t0, .Lbad_unit
    ld t0, 8(s2)
    bnez t0, .Lbad_unit
    li t1, 16
.Ldelivery_return:
    bne a1, t1, .Lbad_unit
    ld t0, 0(s2)
    srli t1, t0, 16
    bnez t1, .Lbad_unit
    or a3, a0, t0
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
    li t2, {timer_word}
    ld t1, 0(t2)
    .globl limen_published_wait_first
limen_published_wait_first:
    ld t0, 0(t2)
    beq t0, t1, limen_published_wait_first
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
    li t2, {timer_word}
    ld t1, 0(t2)
    .globl limen_published_wait_second
limen_published_wait_second:
    ld t0, 0(t2)
    beq t0, t1, limen_published_wait_second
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
    li t2, {plic_ready}
    li t0, 1
    amoswap.d.rl zero, t0, (t2)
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
    li t2, {plic_ready}
    li t0, 2
    amoswap.d.rl zero, t0, (t2)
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
    // Request the two read grants. Only this User knows the EDU register
    // protocol. Each return to the supervisor ends the current CPU loan.
    .globl limen_user_edu
limen_user_edu:
    mv s0, a0
    li a1, 3
    .globl limen_user_edu_read
limen_user_edu_read:
    ecall
    li t0, {first_bar}
    li t1, {second_bar}
    li t2, 0x40000
    li t3, 4
    li t4, 1
    sw s0, 0x80(t0)
    sw t2, 0x88(t0)
    sw t3, 0x90(t0)
    sw s0, 0x80(t1)
    sw t2, 0x88(t1)
    sw t3, 0x90(t1)
    fence iorw, iorw
    sw t4, 0x98(t0)
    fence iorw, iorw
    sw t4, 0x98(t1)
    fence iorw, iorw
    .globl limen_user_edu_sent
limen_user_edu_sent:
    ecall
    // Request just the peer for writeback, after the original drain.
    mv a0, s0
    li a1, 0x102
    .globl limen_user_edu_write
limen_user_edu_write:
    ecall
    li t1, {second_bar}
    li t2, 0x40000
    li t3, 4
    li t4, 3
    sw t2, 0x80(t1)
    sw s0, 0x88(t1)
    sw t3, 0x90(t1)
    fence iorw, iorw
    sw t4, 0x98(t1)
    fence iorw, iorw
    .globl limen_user_edu_done
limen_user_edu_done:
    ecall
    .globl limen_user_edu_probe
limen_user_edu_probe:
    sw zero, 0x90(a0)
    ecall
    .option pop
    .balign 4096
    .popsection
"#,
    first_bar = const FIRST_BAR,
    second_bar = const SECOND_BAR,
    already_published = const limen_treaty::reply::Transport::AlreadyPublished as u64,
    busy = const limen_treaty::reply::Transport::Busy as u64,
    expired = const limen_treaty::reply::Transport::Expired as u64,
    invalid_sequence = const limen_treaty::reply::Transport::InvalidSequence as u64,
    doorbell_word = const STACK + 8,
    plic_word = const STACK + 16,
    timer_word = const STACK + 24,
    plic_ready = const STACK + 32,
    delivery_request = const limen_treaty::control::REQUEST,
    delivery_buffer = const limen_treaty::control::REQUEST | (1u64 << 32),
    delivery_recall = const limen_treaty::control::RECALL | (1u64 << 32),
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

fn map_image(tree: &mut Tree<'_>, pages: &[(u64, u64, LeafAccess)], stack: u64) {
    let text = (&raw const limen_user_witness).addr() as u64;
    let script = ROUTES.0.get().addr() as u64;
    for &(address, physical, access) in [
        (TEXT, text, LeafAccess::ReadExecute),
        (ROUTE_CASES, script, LeafAccess::ReadOnly),
    ]
    .iter()
    .chain(pages)
    {
        let leaf = tree.node(0, address);
        tree.node(1, address);
        tree.node(2, address);
        let index = FORMAT.index(InternalAddress::new(address), 0).unwrap();
        // Only the immutable code and script have User aliases in both
        // roots. The original writable aliases are supervisor-only.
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
    let leaf = tree.find(0, stack).unwrap();
    let guard = FORMAT.index(InternalAddress::new(stack - PAGE), 0).unwrap();
    assert_eq!(read_private(leaf.store, leaf.id, guard, Fast).unwrap(), 0);
}

pub(super) fn map(tree: &mut Tree<'_>) {
    map_image(
        tree,
        &[
            (
                STACK,
                USER_STACK.0.get().addr() as u64,
                LeafAccess::ReadWrite,
            ),
            (
                OBSERVER_STACK,
                OBSERVATION_STACK.0.get().addr() as u64,
                LeafAccess::ReadWrite,
            ),
            (
                ARGUMENTS,
                (&raw const START).addr() as u64,
                LeafAccess::ReadOnly,
            ),
        ],
        STACK,
    );
}

pub(super) const SENDER_OUTPUT: u64 = 0x4000_b000;
static SENDER_RESULT: Stack = Stack(UnsafeCell::new([0; PAGE as usize]));
const SENDER_PAGE: u64 = PAGEABLE_INPUT & !(PAGE - 1);

pub(super) fn map_sender(tree: &mut Tree<'_>) {
    map_image(
        tree,
        &[
            (
                OBSERVER_STACK,
                SENDER_STACK.0.get().addr() as u64,
                LeafAccess::ReadWrite,
            ),
            (
                SENDER_OUTPUT,
                SENDER_RESULT.0.get().addr() as u64,
                LeafAccess::ReadWrite,
            ),
            (
                SENDER_PAGE,
                SENDER_BUFFER.0.get().addr() as u64,
                LeafAccess::ReadWrite,
            ),
        ],
        OBSERVER_STACK,
    );
}

pub(super) fn appoint_sender(
    slot: &limen_server::custody::internal::DeckSlot,
    id: limen_server::basis::mapping::DeckId,
) {
    use core::mem::MaybeUninit;
    use metal::memory::mmu::internal::BootWords;
    static mut WORDS: MaybeUninit<BootWords> = MaybeUninit::uninit();
    static mut REPEAT: MaybeUninit<BootWords> = MaybeUninit::uninit();
    let page = |base: usize| extent(base as u64, base as u64 + PAGE);
    let input = (
        InternalAddress::new(PAGEABLE_INPUT),
        page(SENDER_BUFFER.0.get().addr()),
    );
    let output = (
        InternalAddress::new(SENDER_OUTPUT),
        page(SENDER_RESULT.0.get().addr()),
    );
    // Both leaves remain private and fixed until after native withdrawal.
    unsafe {
        let empty = &mut *(&raw mut WORDS);
        let (empty, _) = slot
            .appoint_boot_buffers::<32, 19>(id, input, (output.0, input.1), empty, Fast)
            .unwrap_err();
        slot.appoint_boot_buffers::<32, 19>(id, input, output, empty, Fast)
            .map_err(|(_, e)| e)
            .unwrap();
        assert!(matches!(
            slot.appoint_boot_buffers::<32, 19>(id, input, output, &mut *(&raw mut REPEAT), Fast),
            Err((_, limen_server::basis::mapping::Error::Busy))
        ));
    }
}

pub(super) fn install_sender_trap() {
    static SENDER_TRAP: RuntimeTrap = RuntimeTrap::new(HOOK.entry(), Sources::Software);
    unsafe { SENDER_TRAP.install() }.unwrap();
}

pub(super) fn check_sender_words() {
    // This sender has ended. The next script has not been admitted.
    let read = |at: u64| {
        let offset = (at - SENDER_PAGE) as usize;
        assert!(offset.is_multiple_of(8) && offset <= PAGE as usize - 8);
        unsafe {
            SENDER_BUFFER
                .0
                .get()
                .cast::<u8>()
                .add(offset)
                .cast::<u64>()
                .read_volatile()
        }
    };
    assert_eq!(read(PAGEABLE_INPUT), 0x759);
    assert_eq!(
        [
            read(PAGEABLE_OUTPUT),
            read(PAGEABLE_OUTPUT + 8),
            read(PAGEABLE_OUTPUT + 16)
        ],
        [4 << 16, 1, 0]
    );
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
        Err((_, limen_server::basis::mapping::Error::Busy))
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
        limen_server::basis::material::table::TableError,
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

// Two empty slots in the exclusive low User leaf table.
pub(super) const FIRST_BAR: u64 = DYNAMIC;
pub(super) const SECOND_BAR: u64 = 0x4000_b000;

pub(super) fn check_bars_closed() {
    let entry = user_address(&raw const limen_user_edu_probe);
    for address in [FIRST_BAR, SECOND_BAR] {
        let report = enter(Context::current().unwrap(), entry, address as usize).report();
        assert_eq!(
            (report.cause, report.pc, report.address),
            (15, entry, address as usize + 0x90)
        );
    }
}

pub(super) fn edu_read(address: u32) -> ([usize; 2], UserContinuation) {
    let entry = user_address(&raw const limen_user_edu);
    let capture = enter(Context::current().unwrap(), entry, address as usize);
    request(capture, &raw const limen_user_edu_read)
}

pub(super) fn edu_write(saved: UserContinuation) -> ([usize; 2], UserContinuation) {
    let capture = unsafe { TRAP.enter_user(saved) }.ok().unwrap();
    request(capture, &raw const limen_user_edu_write)
}

fn request(capture: UserCapture, pc: *const u8) -> ([usize; 2], UserContinuation) {
    let report = capture.report();
    assert_eq!((report.cause, report.pc), (8, user_address(pc)));
    (report.arguments, capture.after_call().ok().unwrap())
}

// Return the capture to the lender even on a fault. Revoke the pages
// before inspecting the result or using either supervisor mapping again.
pub(super) unsafe fn run_driver(saved: UserContinuation) -> Result<UserCapture, UserError> {
    unsafe { TRAP.enter_user(saved) }
}

pub(super) fn after_read(capture: UserCapture) -> UserContinuation {
    request(capture, &raw const limen_user_edu_sent).1
}

pub(super) fn after_write(capture: UserCapture) {
    let report = capture.report();
    assert_eq!(
        (report.cause, report.pc),
        (8, user_address(&raw const limen_user_edu_done))
    );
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
    deck: limen_server::basis::mapping::DeckId,
    binding: limen_server::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::mapping::DeckPermit>,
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
                continuation::fault,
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
    assert_eq!(execution.units.deck(unit), Ok(Some(deck)));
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

pub(super) fn identify_entry() -> usize {
    user_address(&raw const limen_user_identify_start)
}

pub(super) fn delivery_entry() -> usize {
    user_address(&raw const limen_user_delivery)
}

pub(super) fn submit_entry() -> usize {
    user_address(&raw const limen_user_submit_start)
}

pub(super) fn route_words() -> *mut u64 {
    ROUTES.0.get().cast()
}

pub(super) fn stack_alias() -> u64 {
    USER_STACK.0.get().addr() as u64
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

// Separate aligned words below BOOT_OUTPUT. User only reads the native
// stop count and announces each PLIC wait independently of device service.
pub(super) fn published_timer_count() -> &'static core::sync::atomic::AtomicU64 {
    unsafe { core::sync::atomic::AtomicU64::from_ptr(USER_STACK.0.get().cast::<u64>().add(3)) }
}

pub(super) fn tick() {
    published_timer_count().fetch_add(1, core::sync::atomic::Ordering::Release);
}

pub(super) fn published_plic_ready() -> &'static core::sync::atomic::AtomicU64 {
    unsafe { core::sync::atomic::AtomicU64::from_ptr(USER_STACK.0.get().cast::<u64>().add(4)) }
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
        metal_riscv64::interrupt::timer::{Failure, State},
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
    assert!(matches!(
        rejected,
        Err(UserTimerError::Timer(Failure::Range))
    ));
    assert_eq!(timer.state(), State::Idle);

    // Even an originally future target can expire before entry. The
    // caller may not silently move that deadline or consume a comparison.
    let window = Duration::from_millis(20);
    let stale = clock.sample().unwrap().after(window).unwrap();
    let count = clock.count_for(stale).unwrap();
    while clock.sample().unwrap().count() < count {
        core::hint::spin_loop();
    }
    let expired = current
        .enter_user_step(current.user_step().unwrap(), || unsafe {
            trap.enter_user_until(prepare(), timer, stale)
        })
        .unwrap();
    assert!(matches!(
        expired,
        Err(UserTimerError::Timer(Failure::Range))
    ));
    assert_eq!(timer.state(), State::Idle);
    assert!(!timer.pending().unwrap());
    assert_eq!(current.occupancy(), Ok(occupied));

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
    // This window tests the original native comparison. Appoint it
    // once, after Current revalidates the Unit and Room and immediately
    // before the timed call. No retry can replace an appointed target.
    let (before, deadline, captured) = current
        .enter_user_step(current.user_step().unwrap(), || {
            let before = clock.sample().unwrap();
            let deadline = before.after(window).unwrap();
            let captured = unsafe { trap.enter_user_until(original, timer, deadline) };
            (before, deadline, captured)
        })
        .unwrap();
    let captured = captured.unwrap_or_else(|error| {
        let count = clock.sample().map(|sample| sample.count());
        panic!(
            "User timer entry failed {error:?}, start {}, deadline {:?}, observed {count:?}",
            before.count(),
            clock.count_for(deadline),
        );
    });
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
    assert_eq!(Some(accepted.comparison()), clock.count_for(deadline));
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
        .expect("resume User before the second comparison");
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
    write("PASS user-timer-window expired-entry-denied=1 exact-comparison=1 no-retry=1\n");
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
        interrupt::treaty::reception::ipi::Receiver,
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
