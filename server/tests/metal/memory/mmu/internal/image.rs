//! Execute a fixed position-independent RV64 function from an ordinary image Cell.
use super::*;

core::arch::global_asm!(
    ".pushsection .text.limen_rx_witness, \"ax\"",
    ".balign 4",
    ".global limen_rx_witness_start",
    "limen_rx_witness_start:",
    "addi a0, zero, 37",
    "ret",
    ".global limen_rx_witness_end",
    "limen_rx_witness_end:",
    ".popsection",
);
unsafe extern "C" {
    static limen_rx_witness_start: u8;
    static limen_rx_witness_end: u8;
}

static SPEND: InitialSpend = InitialSpend::for_executable_cells();
static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
static SOURCE: CellConstruction = CellConstruction::new();
static ACCESS: AccessPreparation = AccessPreparation::new();

#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut LocalNest<'_, '_>,
    allowance: &Allowance,
    physical: PhysicalRange,
    mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    slot: &'static CellSlot,
    address: u64,
    table: Table,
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
            &SPEND,
            &ALLOCATION,
            &SOURCE,
            Some(image),
        )
    };
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let grant = |rights| {
        SOURCE.prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(owner.context(), rights),
            &ACCESS,
            Fast,
        )
    };
    assert_eq!(grant(Rights::READ_WRITE), Err(cell::Error::Scope));
    let access = grant(Rights::READ_EXECUTE).unwrap();
    let id = unsafe {
        owner.map(
            nest::Placement::Standalone,
            InternalAddress::new(address),
            &ACCESS,
            access,
            Fast,
        )
    }
    .unwrap()
    .projection();
    let active = |owner: &mut LocalNest<'_, '_>| {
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
    assert_eq!(rx & 0xe, 0xa);
    let first = owner.observe_projection(id).unwrap().revision;
    let second = owner
        .begin_protect(id, first, Rights::READ, None, Fast)
        .unwrap();
    active(owner);
    assert_eq!(unsafe { descriptor(table, address) } & 0xe, 2);
    assert!(
        owner
            .begin_protect(id, second, Rights::READ_EXECUTE, None, Fast)
            .is_err()
    );
    let replacement = SOURCE
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(owner.context(), Rights::READ_EXECUTE),
            &ACCESS,
            Fast,
        )
        .unwrap();
    owner
        .begin_protect(
            id,
            second,
            Rights::READ_EXECUTE,
            Some((&ACCESS, replacement)),
            Fast,
        )
        .unwrap();
    active(owner);
    assert_eq!(run(), 37);
    owner.begin_unmap(id.mapping()).unwrap();
    while unsafe { owner.advance_projection(id, Fast) }.unwrap() != ProjectionProgress::Removed {}
    assert_eq!(unsafe { descriptor(table, address) }, 0);
    SOURCE.shut(cell, Fast).unwrap();
    SOURCE.release(cell).unwrap();
    let mut retired = None;
    unsafe { SOURCE.retire(cell, &mut retired, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { retired.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(balance));
    limen_server::metal::platform::boot::treaty::write(
        "PASS ordinary-rx fetch=2 no-write=1 narrow=1 reauthorize=1 refund=1\n",
    );
}
