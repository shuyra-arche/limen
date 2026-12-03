//! Execute a fixed position-independent native function from an ordinary image Cell.
use super::*;
use limen_server::cross::mapping::internal::Custody;

#[cfg(target_arch = "riscv64")]
#[path = "../riscv64/internal/image_fault.rs"]
mod riscv64;

#[cfg(target_arch = "riscv64")]
pub(crate) use riscv64::{expect_fetch_fault, expect_store_fault};

#[cfg_attr(target_arch = "aarch64", path = "../aarch64/fetch.rs")]
#[cfg_attr(target_arch = "x86_64", path = "../x86_64/fetch.rs")]
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
mod uefi_fetch;

macro_rules! witness {
    ($result:literal) => {
        core::arch::global_asm!(
            ".text",
            ".p2align 2",
            ".globl limen_rx_witness_start",
            "limen_rx_witness_start:",
            $result,
            "ret",
            ".globl limen_rx_witness_end",
            "limen_rx_witness_end:"
        );
    };
}
#[cfg(target_arch = "riscv64")]
witness!("addi a0, zero, 37");
#[cfg(target_arch = "aarch64")]
witness!("mov w0, #37");
#[cfg(target_arch = "x86_64")]
witness!("mov eax, 37");

fn check_descriptor(word: u64, executable: bool) {
    #[cfg(target_arch = "riscv64")]
    assert_eq!(word & 0xe, if executable { 0xa } else { 2 });
    #[cfg(target_arch = "x86_64")]
    assert_eq!(
        word & ((1 << 63) | 3),
        if executable { 1 } else { 1 | (1 << 63) }
    );
    #[cfg(target_arch = "aarch64")]
    {
        assert_ne!(word & (1 << 7), 0);
        assert_eq!(word & (1 << 53) == 0, executable);
        assert_ne!(word & (1 << 54), 0);
    }
}
unsafe extern "C" {
    static limen_rx_witness_start: u8;
    static limen_rx_witness_end: u8;
}

pub(crate) struct Image {
    spend: InitialSpend,
    allocation: AllocationConstruction,
    source: CellOrigin,
    access: AccessPreparation,
}

impl Image {
    pub(crate) const fn new() -> Self {
        Self {
            spend: InitialSpend::for_executable_cells(),
            allocation: AllocationConstruction::new(),
            source: CellOrigin::new(),
            access: AccessPreparation::new(),
        }
    }
}

#[inline(never)]
pub(crate) unsafe fn check(
    fixture: &'static Image,
    owner: &mut Custody<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellSlot,
    address: u64,
    table: Table,
    while_executable: impl FnOnce(extern "C" fn() -> usize),
) {
    let start = &raw const limen_rx_witness_start;
    let length = (&raw const limen_rx_witness_end).addr() - start.addr();
    let image = unsafe { core::slice::from_raw_parts(start, length) };
    let balance = allowance.balance().unwrap();
    let (cell, allocation) = unsafe {
        publish_initialized(
            allowance,
            physical,
            mapped,
            slot,
            &fixture.spend,
            &fixture.allocation,
            &fixture.source,
            Some(image),
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let grant = |rights| {
        fixture.source.prepare(
            cell,
            bytes,
            cell::AccessRequest::for_admitted(owner.context(), owner.qualification().id(), rights),
            &fixture.access,
            Fast,
        )
    };
    assert_eq!(grant(Rights::READ_WRITE), Err(cell::Error::Scope));
    let access = grant(Rights::READ_EXECUTE).unwrap();
    let id = unsafe {
        owner.map(
            nest::Placement::Standalone,
            InternalAddress::new(address),
            &fixture.access,
            access,
            Fast,
        )
    }
    .unwrap();
    let active = |owner: &mut Custody<'_, '_>| {
        for _ in 0..8 {
            if unsafe { owner.advance_projection(id, Fast) }.unwrap() == ProjectionProgress::Active
            {
                return;
            }
        }
        panic!("ordinary RX projection did not settle");
    };
    active(owner);
    // The fixture controls this exact ABI, the image end, this processor and the lifetime of both mappings.
    let run = unsafe { core::mem::transmute::<usize, extern "C" fn() -> usize>(address as usize) };
    assert_eq!(run(), 37);
    let rx = unsafe { descriptor(table, address) };
    check_descriptor(rx, true);
    while_executable(run);
    let first = owner.nest().observe_projection(id).unwrap().revision;
    let second = owner
        .begin_protect(id, first, Rights::READ, None, Fast)
        .unwrap();
    active(owner);
    check_descriptor(unsafe { descriptor(table, address) }, false);
    #[cfg(target_arch = "riscv64")]
    unsafe {
        expect_fetch_fault(address)
    };
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    unsafe {
        uefi_fetch::expect_fetch_fault(address, true);
    }
    assert!(
        owner
            .begin_protect(id, second, Rights::READ_EXECUTE, None, Fast)
            .is_err()
    );
    let replacement = fixture
        .source
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ_EXECUTE,
            ),
            &fixture.access,
            Fast,
        )
        .unwrap();
    owner
        .begin_protect(
            id,
            second,
            Rights::READ_EXECUTE,
            Some((&fixture.access, replacement)),
            Fast,
        )
        .unwrap();
    active(owner);
    assert_eq!(run(), 37);
    owner.nest().begin_unmap(id.mapping()).unwrap();
    assert!(
        (0..8).any(|_| unsafe { owner.advance_projection(id, Fast) }.unwrap()
            == ProjectionProgress::Removed)
    );
    assert_eq!(unsafe { descriptor(table, address) }, 0);
    #[cfg(target_arch = "riscv64")]
    unsafe {
        expect_fetch_fault(address)
    };
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    unsafe {
        uefi_fetch::expect_fetch_fault(address, false);
    }
    fixture.source.shut(cell, Fast).unwrap();
    fixture.source.release_grant(cell).unwrap();
    let mut retired = None;
    unsafe { fixture.source.retire(cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(balance));
    limen_server::metal::platform::boot::treaty::write(
        "PASS ordinary-rx revoked-fetch-fault=1 unmapped-fetch-fault=1\n",
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS ordinary-rx fetch=2 no-write=1 narrow=1 reauthorize=1 refund=1\n",
    );
}
