//! One trusted EDU on QEMU RV64 virt's coherent, untranslated PCI bus.
use core::{
    arch::asm,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
};
use limen_server::metal::memory::access::treaty::dma::{DmaDirection, RequesterDma};
use limen_server::{
    basis::{
        cell::{
            AccessDiscovery, AccessPreparation, AccessRequest, AccessStorage, CellId, CellOrigin,
            CellSlot, Error, Rights,
            direct::{ByteRequest, Operation, Outcome as CpuOutcome, Permit as CpuPermit},
        },
        pend::{DirectSlot, initial::InitialSpend},
    },
    cross::direct_dma::{CoherentWindow, DirectDma, DmaOwner, Outcome, Permit},
    entry::boot::Boot,
    metal::{
        memory::{
            access::treaty::device::DeviceWindow,
            allocator::treaty::{AllocationConstruction, Config},
        },
        platform::pci::EcamBusMaster,
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{
    ByteLength, ByteOffset, ExternalAddress, InternalAddress, PhysicalRange,
};
#[path = "../../../verify/guest/pci/aperture.rs"]
mod aperture;
#[path = "../../../verify/guest/pci/edu_request.rs"]
mod edu;
#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../../basis/ordinary_ram.rs"]
mod ordinary_ram;
#[path = "../../../verify/guest/pci/virt_dma.rs"]
mod virt_dma;

const START: u64 = 0x8460_0000;
const PAGE: u64 = 4096;
const DATA: u64 = START + 63 * PAGE;
const RID: u16 = 6 << 3;
static COMMANDS: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
static SAW_RUNNING: AtomicBool = AtomicBool::new(false);
static HOLD: AtomicBool = AtomicBool::new(false);
static LOSE_ACK: AtomicBool = AtomicBool::new(false);
fn order() {
    unsafe { asm!("fence iorw, iorw", options(nostack)) };
}

static CELL: CellOrigin = CellOrigin::new();
static CLOSE_BEFORE_ENABLE: limen_server::metal::sync::treaty::TurnLock<Option<CellId>> =
    limen_server::metal::sync::treaty::TurnLock::new(None);

fn order_request() {
    order();
    if let Some(cell) = CLOSE_BEFORE_ENABLE.acquire(Option::take).unwrap() {
        CELL.shut(cell, Fast).unwrap();
    }
}

fn time() -> u64 {
    let value: u64;
    unsafe { asm!("rdtime {}", out(reg) value, options(nostack)) };
    value
}

fn complete<T>(ticks: u64, mut poll: impl FnMut() -> Option<T>) -> T {
    let start = time();
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(
            time().wrapping_sub(start) < ticks,
            "original EDU completion timed out"
        );
        core::hint::spin_loop();
    }
}

struct Driver(DeviceWindow<'static>);
unsafe impl RequesterDma for Driver {
    fn supports(&self, base: ExternalAddress, length: ByteLength, _: DmaDirection) -> bool {
        length.get() == 4 && base.get().is_multiple_of(4) && base.get() <= u64::from(u32::MAX - 3)
    }
    unsafe fn submit(
        &mut self,
        base: ExternalAddress,
        _: ByteLength,
        direction: DmaDirection,
    ) -> bool {
        let direction = match direction {
            DmaDirection::ReadMemory => edu::Direction::FromRam,
            DmaDirection::WriteMemory => edu::Direction::ToRam,
        };
        COMMANDS.fetch_add(1, Ordering::Relaxed);
        unsafe { edu::start(&mut self.0, order, base.get() as u32, direction) };
        // The device's 100 ms virtual timer can have fired by the next MMIO
        // read. Record a live RUN observation whenever execution reaches it.
        if !edu::drained(&mut self.0, order) {
            SAW_RUNNING.store(true, Ordering::Relaxed);
        }
        !LOSE_ACK.swap(false, Ordering::AcqRel)
    }
    fn drained(&mut self) -> bool {
        edu::drained(&mut self.0, order) && !HOLD.load(Ordering::Acquire)
    }
}

struct OriginalConfig {
    range: PhysicalRange,
    command: u8,
    bar: u32,
}

#[inline(never)]
fn controller(boot: &Boot<'_>) -> (DmaOwner, OriginalConfig) {
    let tree = boot.device_tree_description().unwrap();
    // The controller is paid for these buffers within the original Cell.
    let owned = memory::extent(DATA + 8, DATA + 24);
    assert!(virt_dma::inbound(&tree, RID + 1, owned, u32::MAX).is_err());
    assert!(virt_dma::inbound(&tree, RID, owned, 0x0fff_ffff).is_err());
    let limit = boot
        .dtb_memory()
        .unwrap()
        .ram()
        .find(|r| r.covers(owned))
        .unwrap()
        .end()
        .get();
    assert!(virt_dma::inbound(&tree, RID, memory::extent(limit - 1, limit + 1), u32::MAX).is_err());
    let (host, bus) = virt_dma::inbound(&tree, RID, owned, u32::MAX).unwrap();
    let cfg = host.pci_ecam_function(RID).unwrap();
    let mut cfg =
        unsafe { DeviceWindow::admit(cfg, InternalAddress::new(cfg.start().get())) }.unwrap();
    assert_eq!(unsafe { cfg.read_u32(0).unwrap() }, 0x11e8_1234);
    let original = OriginalConfig {
        range: cfg.physical(),
        command: unsafe { cfg.read_u8(4) }.unwrap(),
        bar: unsafe { cfg.read_u32(0x10) }.unwrap(),
    };
    assert_eq!(original.command & 6, 0);
    let bar = aperture::prepare(&mut cfg, host, RID, Some(0), order);
    let registers = memory::extent(bar, bar + (1 << 20));
    let bar = unsafe { DeviceWindow::admit(registers, InternalAddress::new(bar)) }.unwrap();
    let source = unsafe { EcamBusMaster::admit(cfg, order) }
        .map_err(|(_, e)| e)
        .unwrap();
    static mut DRIVER: MaybeUninit<Driver> = MaybeUninit::uninit();
    static mut CONTROL: MaybeUninit<DirectDma> = MaybeUninit::uninit();
    let driver = unsafe { (&mut *(&raw mut DRIVER)).write(Driver(bar)) };
    let path = unsafe { CoherentWindow::admit(owned, bus) }.unwrap();
    let control = unsafe { DirectDma::admit(source, driver, path, order_request) }
        .map_err(|(_, _, e)| e)
        .unwrap();
    (
        unsafe { (&mut *(&raw mut CONTROL)).write(control) }.owner(),
        original,
    )
}

/// Exercise the original resident RAM through four independent CPU byte
/// grants while the coherent device has no pending command.
fn cpu_word(
    cell: &'static CellOrigin,
    id: CellId,
    offset: u64,
    write: Option<u32>,
    permit: limen_server::basis::pend::HoldingAccess<CpuPermit>,
) -> u32 {
    static INPUT: AccessPreparation = AccessPreparation::new();
    let mut bytes = write.unwrap_or_default().to_le_bytes();
    for (i, byte) in bytes.iter_mut().enumerate() {
        let operation = if write.is_some() {
            Operation::Write(*byte)
        } else {
            Operation::Read
        };
        let rights = if write.is_some() {
            Rights::WRITE
        } else {
            Rights::READ
        };
        let at = ByteOffset::new(offset + i as u64)
            .range(ByteLength::new(1))
            .unwrap();
        let access = cell
            .prepare(
                id,
                at,
                AccessRequest::for_direct_bytes(&CPU, rights),
                &INPUT,
                Fast,
            )
            .unwrap();
        CPU.submit(&INPUT, access, permit, operation, Fast).unwrap();
        match (operation, CPU.advance(access, Fast).unwrap()) {
            (Operation::Write(_), CpuOutcome::Written) => (),
            (Operation::Read, CpuOutcome::Read(value)) => *byte = value,
            _ => panic!("original CPU byte result"),
        }
        CPU.forget(access).unwrap();
    }
    u32::from_le_bytes(bytes)
}
static CPU: ByteRequest = ByteRequest::new();

pub(super) fn check(boot: &Boot<'_>) {
    static ALLOCATION: AllocationConstruction = AllocationConstruction::new();
    static SPEND: InitialSpend = InitialSpend::for_cells();
    static mut SLOT: MaybeUninit<CellSlot> = MaybeUninit::uninit();
    static mut ACCESSES: AccessStorage<2> = AccessStorage::new();
    static INPUT: AccessPreparation = AccessPreparation::new();
    static OTHER: AccessPreparation = AccessPreparation::new();
    static CONTROL: DirectSlot<Permit> = DirectSlot::new();
    let ticks = u64::from(
        limen_server::metal::chrono::riscv64::description::RiscvTimebase::describe(
            &boot.device_tree_description().unwrap(),
        )
        .unwrap()
        .unwrap()
        .hertz(),
    ) * 3;
    let (admin, config) = controller(boot);
    let owner = admin.consumer();
    assert_eq!(owner.bus_master_enabled(), Ok(false));
    let extent = memory::extent(START, DATA + PAGE);
    let retired = memory::retirement(boot, extent);
    let mut scratch = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&retired), &mut scratch)
        .unwrap();
    let mut allowance = None;
    unsafe {
        regions.allocator(
            &mut Some(memory::mapped(memory::extent(START, START + 8 * PAGE))),
            Config {
                granule: ByteLength::new(PAGE),
                maximum: extent.length(),
                regions: 1,
                grains: 64,
                roots: 8,
                allocations: 3,
                returns: 3,
                allowances: 1,
                edits: 128,
            },
            PAGE,
            &mut allowance,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    let allowance = allowance.as_ref().unwrap();
    let original = allowance.balance().unwrap();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (cell, allocation) = unsafe {
        ordinary_ram::publish_data(
            allowance,
            memory::extent(DATA, DATA + PAGE),
            memory::mapped,
            slot,
            &SPEND,
            &ALLOCATION,
            &CELL,
        )
    };
    let (permit, revoke) = admin.issue(&CONTROL, Fast).unwrap();
    let prepare = |byte, rights| {
        CELL.prepare(
            cell,
            ByteOffset::new(byte).range(ByteLength::new(4)).unwrap(),
            owner.access_request(rights),
            &INPUT,
            Fast,
        )
        .unwrap()
    };
    static CPU_CONTROL: DirectSlot<CpuPermit> = DirectSlot::new();
    let (cpu, _) = unsafe { CPU.issue(&CPU_CONTROL, Fast) }.unwrap();
    const WORD: u32 = 0x1db4_915e;
    cpu_word(&CELL, cell, 8, Some(WORD), cpu);
    assert_eq!(cpu_word(&CELL, cell, 16, None, cpu), 0);
    let outside = prepare(24, Rights::READ);
    assert_eq!(
        owner.submit(&INPUT, outside, permit, DmaDirection::ReadMemory, Fast),
        Err(Error::Scope)
    );
    assert_eq!(INPUT.observe(), Ok(Some(outside)));
    INPUT.cancel(outside, Fast).unwrap();
    let unaligned = prepare(9, Rights::READ);
    assert_eq!(
        owner.submit(&INPUT, unaligned, permit, DmaDirection::ReadMemory, Fast),
        Err(Error::Access)
    );
    INPUT.cancel(unaligned, Fast).unwrap();
    // The controller grant alone cannot consume a CPU-issued physical audience.
    let other_audience = CELL
        .prepare(
            cell,
            ByteOffset::new(8).range(ByteLength::new(4)).unwrap(),
            AccessRequest::for_direct_bytes(&CPU, Rights::READ),
            &INPUT,
            Fast,
        )
        .unwrap();
    assert_eq!(
        owner.submit(
            &INPUT,
            other_audience,
            permit,
            DmaDirection::ReadMemory,
            Fast
        ),
        Err(Error::Scope)
    );
    assert_eq!(INPUT.observe(), Ok(Some(other_audience)));
    INPUT.cancel(other_audience, Fast).unwrap();
    let read = prepare(8, Rights::READ);
    assert_eq!(
        owner.submit(&INPUT, read, permit, DmaDirection::WriteMemory, Fast),
        Err(Error::Access)
    );
    assert_eq!(COMMANDS.load(Ordering::Relaxed), 0);
    assert_eq!(INPUT.observe(), Ok(Some(read)));
    static EXPIRED: DirectSlot<Permit> = DirectSlot::new();
    let (expired, branch) = admin.issue(&EXPIRED, Fast).unwrap();
    let stale = branch.revoke().unwrap();
    assert!(matches!(
        owner.submit(&INPUT, read, expired, DmaDirection::ReadMemory, Fast),
        Err(Error::Pend(limen_server::basis::pend::Error::Revoked))
    ));
    assert_eq!(INPUT.observe(), Ok(Some(read)));
    expired.release().unwrap();
    assert!((0..32).any(|_| owner.advance_revocation(&stale, Fast).unwrap()));

    assert_eq!(
        owner.submit(&INPUT, read, permit, DmaDirection::ReadMemory, Fast),
        Ok(Outcome::Pending)
    );
    let wait = |id| {
        complete(ticks, || {
            let result = owner.advance(id, Fast).unwrap();
            (result != Outcome::Pending).then_some(result)
        })
    };
    assert_eq!(wait(read), Outcome::Drained);
    assert_eq!(owner.advance(read, Fast), Ok(Outcome::Drained));
    // Until the previous receipt is acknowledged the one request slot is full.
    let copy = prepare(16, Rights::WRITE);
    assert_eq!(
        owner.submit(&INPUT, copy, permit, DmaDirection::WriteMemory, Fast),
        Err(Error::Occupied)
    );
    assert_eq!(INPUT.observe(), Ok(Some(copy)));
    admin.forget(read).unwrap();
    assert_eq!(
        owner.submit(&INPUT, copy, permit, DmaDirection::WriteMemory, Fast),
        Ok(Outcome::Pending)
    );
    assert_eq!(wait(copy), Outcome::Drained);
    admin.forget(copy).unwrap();
    assert_eq!(cpu_word(&CELL, cell, 16, None, cpu), WORD);
    assert_eq!(cpu_word(&CELL, cell, 20, None, cpu), 0);
    cpu.release().unwrap();
    CPU.shut().unwrap();
    // This transfer reaches hardware but loses the submit acknowledgement.
    let write = prepare(20, Rights::WRITE);
    CLOSE_BEFORE_ENABLE
        .acquire(|slot| *slot = Some(cell))
        .unwrap();
    LOSE_ACK.store(true, Ordering::Release);
    assert_eq!(
        owner.submit(&INPUT, write, permit, DmaDirection::WriteMemory, Fast),
        Ok(Outcome::Pending)
    );
    HOLD.store(true, Ordering::Release);
    assert_eq!(owner.original(), Ok(Some(write)));
    assert_eq!(owner.bus_master_enabled(), Ok(true));
    assert!(owner.advance(read, Fast).is_err());
    assert!(
        CELL.prepare(
            cell,
            ByteOffset::new(24).range(ByteLength::new(4)).unwrap(),
            owner.access_request(Rights::READ),
            &OTHER,
            Fast
        )
        .is_err()
    );
    permit.release().unwrap();
    let sweep = revoke.revoke().unwrap();
    admin.shut().unwrap();
    assert!(admin.detach().is_err());
    assert!(CLOSE_BEFORE_ENABLE.acquire(|slot| slot.is_none()).unwrap());
    CELL.release_grant(cell).unwrap();
    let mut cursor = CELL.closed_accesses(cell).unwrap();
    let accepted = (0..2).find_map(|_| match cursor.advance(Fast).unwrap() {
        AccessDiscovery::More => None,
        AccessDiscovery::Accepted { consumer, access } => Some((consumer, access)),
        _ => panic!("original DMA registration"),
    });
    let (consumer, access) = accepted.unwrap();
    assert_eq!(access, write);
    owner
        .accept_closed_access(&mut cursor, consumer, access, Fast)
        .unwrap();
    for _ in 0..8 {
        assert_eq!(owner.advance_revocation(&sweep, Fast), Ok(false));
    }
    assert_eq!(owner.original(), Ok(Some(write)));
    let mut material = None;
    assert!(unsafe { CELL.retire(cell, &mut material, Fast) }.is_err());
    // Hold only delays the drain witness. The EDU driver still reads the
    // real command register, and only RUN clearing can complete its transfer.
    HOLD.store(false, Ordering::Release);
    complete(ticks, || {
        owner
            .advance_revocation(&sweep, Fast)
            .unwrap()
            .then_some(())
    });
    assert_eq!(owner.advance(write, Fast), Ok(Outcome::DrainedUncertain));
    assert_eq!(owner.advance(write, Fast), Ok(Outcome::DrainedUncertain));
    assert_eq!(owner.bus_master_enabled(), Ok(false));
    assert_eq!(COMMANDS.load(Ordering::Relaxed), 3);
    assert!((0..=2).any(|_| match cursor.advance(Fast).unwrap() {
        AccessDiscovery::End => true,
        AccessDiscovery::More => false,
        _ => panic!("retired DMA still appears active"),
    }));
    unsafe { CELL.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.finish(Fast).unwrap().allocation, allocation);
    receipt.acknowledge().unwrap();
    assert_eq!(allowance.balance(), Ok(original));
    // Retire the unconsumed result before returning the original controls.
    assert!(admin.detach().is_err());
    admin.forget(write).unwrap();
    let (mut function, driver) = admin.detach().unwrap();
    assert_eq!(function.physical(), config.range);
    assert_eq!(function.enabled(), Ok(false));
    assert!(driver.drained());
    let mut registers = function.into_configuration();
    unsafe { registers.write_u8(4, config.command) }.unwrap();
    order();
    assert_eq!(unsafe { registers.read_u8(4) }.unwrap(), config.command);
    unsafe { registers.write_u32(0x10, config.bar) }.unwrap();
    order();
    assert_eq!(unsafe { registers.read_u32(0x10) }.unwrap(), config.bar);
    let observation = if SAW_RUNNING.load(Ordering::Relaxed) {
        "OBS direct-pci-dma EDU RUN observed before drain\n"
    } else {
        "OBS direct-pci-dma first command reads already drained\n"
    };
    limen_server::metal::platform::boot::treaty::write(observation);
    limen_server::metal::platform::boot::treaty::write(
        "PASS direct-pci-dma no-iommu=1 from-ram=1 to-ram=1 wrong-range=1 wrong-direction=1 wrong-audience=1 closed-grant=1 capacity=1 delayed-drain=1 unknown-ack=1 revoke-settled=1 no-replay=1 ecam-returned=1 original-refund=1\n",
    );
}
