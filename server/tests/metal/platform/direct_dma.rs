//! One trusted EDU on QEMU RV64 virt's coherent, untranslated PCI bus.
use core::{
    arch::asm,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
};
use guest::command::{CommandControl, Direction};
use limen_server::basis::{
    material::direct::{Access, Control},
    pend::Sweep,
};
use metal::{memory::access::treaty::Drain, model::ExternalRange};
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published},
            cell::CellId,
            hold::{
                Flat, FlatObject, FlatObjectSlot, FlatPermit, FlatRight, FlatStorage, HeldAt,
                RetirementProgress, SlotOperation, SlotRequest, SlotRequestId, SlotResult,
                SlotStorage,
            },
            material::{
                CellObject, CellPermit, CellReturn, CellStorage, Error, Rights,
                direct::{ByteRequest, ControlOwner, Operation, Outcome as CpuOutcome, Permit},
                grip,
            },
            pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply, initial::InitialSpend},
        },
        entry::boot::Boot,
        utils::{
            allocator::treaty::{AllocationConstruction, Config},
            sync::treaty::{TurnLock, TurnMode::Fast},
        },
    },
    metal::{memory::access::treaty::register::RegisterWindow, pci::EcamBusMaster},
};
use {
    limen_treaty::model::PageOffset,
    metal::model::{ByteLength, ByteOffset, InternalAddress, PageCount, PageSize, PhysicalRange},
};
#[path = "../../../../verify/image/guest/pci/aperture.rs"]
mod aperture;
#[path = "../../basis/ordinary_ram/authority.rs"]
mod cell_authority;
#[path = "../../basis/ordinary_ram/supply.rs"]
mod cell_supply;
#[path = "../../basis/ordinary_ram/control.rs"]
mod direct_control;
#[path = "../../../../verify/image/guest/pci/edu_request.rs"]
mod edu;
#[path = "../../basis/hold/native_authority.rs"]
mod flat_authority;
#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../../basis/ordinary_ram/shared.rs"]
mod ordinary_ram;
#[path = "../../basis/pend/supply.rs"]
mod pend_supply;
#[path = "../../../../verify/image/guest/pci/virt_dma.rs"]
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

static CELL_HOME: CageStorage = CageStorage::new();
static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static CELL_RETURN: CellReturn = CellReturn::new();
static CPU_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static DMA_PHYSICAL: HoldingSlot<CellPermit> = HoldingSlot::new();
static FLAT_OBJECT: FlatObjectSlot = FlatObjectSlot::new();
static RELEASE: HoldingSlot<FlatPermit> = HoldingSlot::new();
static CLOSE_REQUEST: SlotRequest = SlotRequest::new();

struct CloseBeforeEnable {
    flat: &'static Flat,
    held: HeldAt,
    cell: CellId,
    release: HoldingAccess<FlatPermit>,
    ticket: SlotRequestId,
}

static CLOSE_BEFORE_ENABLE: TurnLock<Option<CloseBeforeEnable>> = TurnLock::new(None);

fn order_request() {
    order();
    // The original controller has published its accepted request but has
    // not enabled bus mastering. Withdraw the actual physical disposition
    // without acquiring the controller or retaining the receiver's Turn.
    let closing = CLOSE_BEFORE_ENABLE.acquire(Option::take).unwrap();
    if let Some(closing) = closing {
        closing
            .flat
            .release(
                closing.held,
                &CELL_RETURN,
                closing.release,
                closing.ticket,
                Fast,
            )
            .unwrap();
        let receipt = closing.ticket.receipt().unwrap().unwrap();
        assert_eq!(
            receipt.result,
            SlotResult::Released {
                held: closing.held,
                cell: closing.cell,
            }
        );
        closing.ticket.acknowledge(receipt).unwrap();
        assert_eq!(CELL_RETURN.observe(), Ok(Some(closing.cell)));
    }
}

struct ClosingFlat {
    home: CageOwner,
    flat: &'static Flat,
    held: HeldAt,
    release: HoldingAccess<FlatPermit>,
    object: Published<FlatObject>,
    supply: &'static PendPool<FlatPermit>,
}

#[inline(never)]
fn prepare_closing_flat(
    object: &Published<CellObject>,
    cell: CellId,
    supply: &'static PendPool<FlatPermit>,
) -> ClosingFlat {
    static HOME: CageStorage = CageStorage::new();
    static HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
    static HOLD_REQUEST: SlotRequest = SlotRequest::new();
    static mut SLOTS: SlotStorage<1> = SlotStorage::new();
    static mut SLOT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
    static mut FLAT: MaybeUninit<Flat> = MaybeUninit::uninit();
    let slot =
        unsafe { (&mut *(&raw mut SLOT)).write(FlatStorage::new(&mut *(&raw mut SLOTS)).unwrap()) };
    let home = HOME.create().unwrap();
    let at = PageOffset::new(0);
    let pages = PageCount::new(1);
    let window = at
        .range(limen_treaty::model::PageCount::new(pages.get()))
        .unwrap();
    let (flat, issuer, publication) = slot
        .publish_in(
            home.directory(),
            &FLAT_OBJECT,
            pages,
            PageSize::new(PAGE).unwrap(),
            Fast,
        )
        .unwrap();
    let flat: &'static Flat = unsafe { (&mut *(&raw mut FLAT)).write(flat) };
    let (hold, _) = issuer
        .issue(
            flat,
            RootSupply::new(supply, &HOLD),
            window,
            FlatRight::Hold,
            Fast,
        )
        .unwrap();
    let (release, _) = issuer
        .issue(
            flat,
            RootSupply::new(supply, &RELEASE),
            window,
            FlatRight::Release,
            Fast,
        )
        .unwrap();
    let ticket = HOLD_REQUEST
        .prepare(
            SlotOperation::hold_shared(
                flat.id(),
                at,
                hold.reference(),
                object.publication_id(),
                cell,
            ),
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_shared(at, object, cell, hold, ticket, Fast)
        .unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, SlotResult::Held(held));
    ticket.acknowledge(receipt).unwrap();
    hold.release().unwrap();
    flat_authority::root(supply, &publication, hold.pend_id())
        .reclaim(Fast)
        .unwrap();
    ClosingFlat {
        home,
        flat,
        held,
        release,
        object: publication,
        supply,
    }
}

impl ClosingFlat {
    fn arm(&self, cell: CellId) {
        let ticket = CLOSE_REQUEST
            .prepare(
                SlotOperation::release(self.held, self.release.reference(), &CELL_RETURN),
                Fast,
            )
            .unwrap();
        CLOSE_BEFORE_ENABLE
            .acquire(|slot| {
                assert!(
                    slot.replace(CloseBeforeEnable {
                        flat: self.flat,
                        held: self.held,
                        cell,
                        release: self.release,
                        ticket,
                    })
                    .is_none()
                );
            })
            .unwrap();
    }

    #[inline(never)]
    fn finish(self) {
        assert_eq!(self.flat.inspect(self.held.start), Ok(None));
        self.release.release().unwrap();
        flat_authority::root(self.supply, &self.object, self.release.pend_id())
            .reclaim(Fast)
            .unwrap();
        self.home.begin_close().unwrap();
        assert!((0..32).any(|_| self.home.advance_close(Fast).unwrap() == CloseProgress::Retired));
        let returned = FLAT_OBJECT.returned().unwrap().unwrap();
        let (original, delete) = returned.take().unwrap().into_parts();
        assert_eq!(original.id(), self.flat.id());
        returned.retire(Fast).unwrap();
        original.begin_delete(delete, Fast).unwrap();
        assert_eq!(
            self.flat.advance_retirement(delete, Fast),
            Ok(RetirementProgress::Retired)
        );
        delete
            .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
            .unwrap();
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

struct Driver(RegisterWindow<'static>);
unsafe impl CommandControl for Driver {
    fn supports(&self, base: u64, length: u64, _: Direction) -> bool {
        length == 4 && base.is_multiple_of(4) && base <= u64::from(u32::MAX - 3)
    }
    unsafe fn submit(&mut self, base: u64, _: u64, direction: Direction) -> bool {
        let direction = match direction {
            Direction::ReadMemory => edu::Direction::FromRam,
            Direction::WriteMemory => edu::Direction::ToRam,
        };
        COMMANDS.fetch_add(1, Ordering::Relaxed);
        unsafe { edu::start(&mut self.0, order, base as u32, direction) };
        // The device's 100 ms virtual timer can have fired by the next MMIO
        // read. Record a live RUN observation whenever execution reaches it.
        if !edu::drained(&mut self.0, order) {
            SAW_RUNNING.store(true, Ordering::Relaxed);
        }
        !LOSE_ACK.swap(false, Ordering::AcqRel)
    }
}
unsafe impl metal::memory::access::treaty::Drain for Driver {
    fn drained(&mut self) -> bool {
        edu::drained(&mut self.0, order) && !HOLD.load(Ordering::Acquire)
    }
}

// This untranslated fixture owns the entire trusted control path. No
// register or bus address is delegated to an unconfined program.
static GATE: Control = Control::new();

struct Board {
    hardware: Option<(EcamBusMaster<'static>, Driver)>,
    physical: PhysicalRange,
    bus: ExternalRange,
    active: Option<Access>,
    returned: Option<grip::Id>,
}

impl Board {
    fn submit(
        &mut self,
        input: &'static grip::Palm,
        id: grip::Id,
        permit: HoldingAccess<Permit>,
        direction: Direction,
    ) -> Result<Option<bool>, Error> {
        if self.returned.is_some() {
            return Err(Error::Occupied);
        }
        let (function, driver) = self.hardware.as_mut().ok_or(Error::Shut)?;
        if function.enabled().map_err(|_| Error::Access)? || !driver.drained() {
            return Err(Error::Occupied);
        }
        let range = unsafe {
            GATE.accept(
                &mut self.active,
                input,
                id,
                permit,
                guest::command::rights(direction),
                Fast,
                |physical| {
                    if !self.physical.covers(physical) {
                        return Err(Error::Scope);
                    }
                    let offset = physical
                        .start()
                        .distance(self.physical.start())
                        .ok_or(Error::Scope)?;
                    let range = self
                        .bus
                        .start()
                        .advance(offset)
                        .and_then(|a| a.range(physical.length()))
                        .ok_or(Error::Scope)?;
                    if !driver.supports(range.start().get(), range.length().get(), direction) {
                        return Err(Error::Access);
                    }
                    Ok(range)
                },
            )
        }?;
        order_request();
        if unsafe { function.enable() }.is_err() {
            return Ok(None);
        }
        Ok(Some(unsafe {
            driver.submit(range.start().get(), range.length().get(), direction)
        }))
    }

    fn advance(&mut self, id: grip::Id) -> Result<bool, Error> {
        if self.returned == Some(id) {
            return Ok(true);
        }
        if self.active.as_ref().map(Access::id) != Some(id) {
            return Err(Error::Scope);
        }
        Self::finish(
            self.hardware.as_mut().ok_or(Error::Shut)?,
            &mut self.active,
            &mut self.returned,
        )?;
        Ok(self.returned == Some(id))
    }

    fn finish(
        (function, driver): &mut (EcamBusMaster<'static>, Driver),
        active: &mut Option<Access>,
        returned: &mut Option<grip::Id>,
    ) -> Result<(), Error> {
        if driver.drained() {
            function.stop().map_err(|_| Error::Access)?;
            order_request();
            *returned = Some(unsafe { Access::settle(active, Fast) }?);
        }
        Ok(())
    }

    fn advance_revocation(&mut self, sweep: &Sweep) -> Result<bool, Error> {
        Access::advance_revocation(&mut self.active, sweep, Fast, |active| {
            Self::finish(
                self.hardware.as_mut().ok_or(Error::Shut)?,
                active,
                &mut self.returned,
            )
        })
    }

    fn original(&self) -> Option<grip::Id> {
        self.active.as_ref().map(Access::id).or(self.returned)
    }

    fn forget(&mut self, id: grip::Id) -> Result<(), Error> {
        if self.returned != Some(id) {
            return Err(Error::Scope);
        }
        self.returned = None;
        Ok(())
    }

    fn detach(&mut self) -> Result<(EcamBusMaster<'static>, Driver), Error> {
        let (function, driver) = self.hardware.as_mut().ok_or(Error::Shut)?;
        if !GATE.is_shut()?
            || self.active.is_some()
            || self.returned.is_some()
            || !driver.drained()
            || function.enabled().map_err(|_| Error::Access)?
        {
            return Err(Error::Occupied);
        }
        Ok(self.hardware.take().unwrap())
    }
}

struct OriginalConfig {
    range: PhysicalRange,
    command: u8,
    bar: u32,
}

#[inline(never)]
fn controller(boot: &Boot<'_>) -> (&'static mut Board, OriginalConfig) {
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
        unsafe { RegisterWindow::admit(cfg, InternalAddress::new(cfg.start().get())) }.unwrap();
    assert_eq!(unsafe { cfg.read_u32(0).unwrap() }, 0x11e8_1234);
    let original = OriginalConfig {
        range: cfg.physical(),
        command: unsafe { cfg.read_u8(4) }.unwrap(),
        bar: unsafe { cfg.read_u32(0x10) }.unwrap(),
    };
    assert_eq!(original.command & 6, 0);
    let bar = aperture::prepare(&mut cfg, host, RID, Some(0), order);
    let registers = memory::extent(bar, bar + (1 << 20));
    let bar = unsafe { RegisterWindow::admit(registers, InternalAddress::new(bar)) }.unwrap();
    let source = unsafe { EcamBusMaster::admit(cfg, order) }
        .map_err(|(_, e)| e)
        .unwrap();
    static mut BOARD: MaybeUninit<Board> = MaybeUninit::uninit();
    assert_eq!(owned.length(), bus.length());
    let mut hardware = (source, Driver(bar));
    assert_eq!(hardware.0.enabled(), Ok(false));
    assert!(hardware.1.drained());
    let board = Board {
        hardware: Some(hardware),
        physical: owned,
        bus,
        active: None,
        returned: None,
    };
    (unsafe { (&mut *(&raw mut BOARD)).write(board) }, original)
}

/// Exercise the original resident RAM through four independent CPU byte
/// grants while the coherent device has no pending command.
fn cpu_word(
    physical: HoldingAccess<CellPermit>,
    offset: u64,
    write: Option<u32>,
    permit: limen_server::basis::pend::HoldingAccess<Permit>,
) -> u32 {
    static INPUT: grip::Palm = grip::Palm::new();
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
        let access = INPUT
            .prepare(
                physical,
                at,
                grip::Spec::for_direct_bytes(&CPU, rights),
                Fast,
            )
            .unwrap();
        CPU.submit_prepared(&INPUT, access, permit, operation, Fast)
            .unwrap();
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
    static mut SLOT: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    static mut ACCESSES: grip::Pool<2> = grip::Pool::new();
    static INPUT: grip::Palm = grip::Palm::new();
    static OTHER: grip::Palm = grip::Palm::new();
    static CONTROL: HoldingSlot<Permit> = HoldingSlot::new();
    let ticks = u64::from(
        metal_riscv64::chrono::description::RiscvTimebase::describe(
            &boot.device_tree_description().unwrap(),
        )
        .unwrap()
        .unwrap()
        .hertz(),
    ) * 3;
    let (owner, config) = controller(boot);
    assert_eq!(owner.hardware.as_mut().unwrap().0.enabled(), Ok(false));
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
                allocations: 9,
                returns: 9,
                allowances: 1,
                edits: 128,
            },
            7 * PAGE,
            &mut allowance,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    let allowance = allowance.as_ref().unwrap();
    let original = allowance.balance().unwrap();
    let funding = unsafe {
        cell_supply::fund(
            allowance,
            memory::extent(START + 8 * PAGE, START + 10 * PAGE),
            memory::mapped,
        )
    };
    let supply = funding.pend;
    static mut FLAT_SUPPLY: pend_supply::Storage<FlatPermit> = pend_supply::Storage::new();
    let flat_funding = unsafe {
        (&mut *(&raw mut FLAT_SUPPLY)).fund(
            allowance,
            memory::extent(START + 10 * PAGE, START + 12 * PAGE),
            memory::mapped,
        )
    };
    static mut CONTROLS: pend_supply::Storage<Permit> = pend_supply::Storage::new();
    let control_funding = unsafe {
        (&mut *(&raw mut CONTROLS)).fund(
            allowance,
            memory::extent(START + 12 * PAGE, START + 14 * PAGE),
            memory::mapped,
        )
    };
    let controls = control_funding.pend;
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(CellStorage::for_general(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let home = CELL_HOME.create().unwrap();
    let (object, cell, allocation) = unsafe {
        ordinary_ram::publish_shared(
            allowance,
            memory::extent(DATA, DATA + PAGE),
            memory::mapped,
            slot,
            &SPEND,
            &ALLOCATION,
            &home,
            &CELL_OBJECT,
            &CELL_RETURN,
            None,
        )
    };
    let closing = prepare_closing_flat(&object, cell, flat_funding.pend);
    let extent = ByteOffset::new(0).range(ByteLength::new(PAGE)).unwrap();
    let (cpu_physical, _) = object
        .issue_access(
            RootSupply::new(supply, &CPU_PHYSICAL),
            extent,
            grip::Spec::for_direct_bytes(&CPU, Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    let (dma_physical, _) = object
        .issue_access(
            RootSupply::new(supply, &DMA_PHYSICAL),
            extent,
            GATE.access_request(Rights::READ_WRITE),
            Fast,
        )
        .unwrap();
    static DMA_OBJECT: ObjectSlot<ControlOwner> = ObjectSlot::new();
    static CPU_OBJECT: ObjectSlot<ControlOwner> = ObjectSlot::new();
    let dma_control = unsafe { GATE.publish(home.directory(), &DMA_OBJECT, Fast) }.unwrap();
    let cpu_control = unsafe { CPU.publish_in(home.directory(), &CPU_OBJECT, Fast) }.unwrap();
    let (permit, revoke) = dma_control
        .issue(RootSupply::new(controls, &CONTROL), Fast)
        .unwrap();
    let prepare = |byte, rights| {
        INPUT
            .prepare(
                dma_physical,
                ByteOffset::new(byte).range(ByteLength::new(4)).unwrap(),
                GATE.access_request(rights),
                Fast,
            )
            .unwrap()
    };
    static CPU_CONTROL: HoldingSlot<Permit> = HoldingSlot::new();
    let (cpu, _) = cpu_control
        .issue(RootSupply::new(controls, &CPU_CONTROL), Fast)
        .unwrap();
    const WORD: u32 = 0x1db4_915e;
    cpu_word(cpu_physical, 8, Some(WORD), cpu);
    assert_eq!(cpu_word(cpu_physical, 16, None, cpu), 0);
    let outside = prepare(24, Rights::READ);
    assert_eq!(
        owner.submit(&INPUT, outside, permit, Direction::ReadMemory),
        Err(Error::Scope)
    );
    assert_eq!(INPUT.observe(), Ok(Some(outside)));
    INPUT.cancel(outside, Fast).unwrap();
    let unaligned = prepare(9, Rights::READ);
    assert_eq!(
        owner.submit(&INPUT, unaligned, permit, Direction::ReadMemory),
        Err(Error::Access)
    );
    INPUT.cancel(unaligned, Fast).unwrap();
    // The controller grant alone cannot consume a CPU-issued physical audience.
    let other_audience = INPUT
        .prepare(
            cpu_physical,
            ByteOffset::new(8).range(ByteLength::new(4)).unwrap(),
            grip::Spec::for_direct_bytes(&CPU, Rights::READ),
            Fast,
        )
        .unwrap();
    assert_eq!(
        owner.submit(&INPUT, other_audience, permit, Direction::ReadMemory),
        Err(Error::Scope)
    );
    assert_eq!(INPUT.observe(), Ok(Some(other_audience)));
    INPUT.cancel(other_audience, Fast).unwrap();
    let read = prepare(8, Rights::READ);
    assert_eq!(
        owner.submit(&INPUT, read, permit, Direction::WriteMemory),
        Err(Error::Access)
    );
    assert_eq!(COMMANDS.load(Ordering::Relaxed), 0);
    assert_eq!(INPUT.observe(), Ok(Some(read)));
    static EXPIRED: HoldingSlot<Permit> = HoldingSlot::new();
    let (expired, branch) = dma_control
        .issue(RootSupply::new(controls, &EXPIRED), Fast)
        .unwrap();
    let stale = branch.revoke().unwrap();
    assert!(matches!(
        owner.submit(&INPUT, read, expired, Direction::ReadMemory),
        Err(Error::Pend(limen_server::basis::pend::Error::Revoked))
    ));
    assert_eq!(INPUT.observe(), Ok(Some(read)));
    expired.release().unwrap();
    assert!((0..32).any(|_| owner.advance_revocation(&stale).unwrap()));

    assert_eq!(
        owner.submit(&INPUT, read, permit, Direction::ReadMemory),
        Ok(Some(true))
    );
    assert_eq!(owner.forget(read), Err(Error::Scope));
    let wait = |owner: &mut Board, id| {
        complete(ticks, || {
            let result = owner.advance(id).unwrap();
            result.then_some(result)
        })
    };
    assert_eq!(wait(owner, read), true);
    assert_eq!(owner.advance(read), Ok(true));
    // Until the previous receipt is acknowledged the one request slot is full.
    let copy = prepare(16, Rights::WRITE);
    assert_eq!(
        owner.submit(&INPUT, copy, permit, Direction::WriteMemory),
        Err(Error::Occupied)
    );
    assert_eq!(INPUT.observe(), Ok(Some(copy)));
    owner.forget(read).unwrap();
    assert_eq!(
        owner.submit(&INPUT, copy, permit, Direction::WriteMemory),
        Ok(Some(true))
    );
    assert_eq!(wait(owner, copy), true);
    assert_eq!(owner.forget(read), Err(Error::Scope));
    assert_eq!(owner.original(), Some(copy));
    owner.forget(copy).unwrap();
    assert_eq!(cpu_word(cpu_physical, 16, None, cpu), WORD);
    assert_eq!(cpu_word(cpu_physical, 20, None, cpu), 0);
    cpu.release().unwrap();
    CPU.shut().unwrap();
    direct_control::finish(cpu_control, &CPU_OBJECT, controls, &[cpu.pend_id()]);
    cpu_physical.release().unwrap();
    cell_authority::root(supply, &object, cpu_physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    // This transfer reaches hardware but loses the submit acknowledgement.
    let write = prepare(20, Rights::WRITE);
    closing.arm(cell);
    LOSE_ACK.store(true, Ordering::Release);
    let acknowledgement = owner
        .submit(&INPUT, write, permit, Direction::WriteMemory)
        .unwrap();
    assert_eq!(acknowledgement, Some(false));
    HOLD.store(true, Ordering::Release);
    assert_eq!(owner.original(), Some(write));
    assert_eq!(owner.hardware.as_mut().unwrap().0.enabled(), Ok(true));
    assert!(owner.advance(read).is_err());
    assert_eq!(
        OTHER.prepare(
            dma_physical,
            ByteOffset::new(24).range(ByteLength::new(4)).unwrap(),
            GATE.access_request(Rights::READ),
            Fast,
        ),
        Err(Error::Shut)
    );
    assert_eq!(OTHER.observe(), Ok(None));
    permit.release().unwrap();
    let sweep = revoke.revoke().unwrap();
    GATE.shut().unwrap();
    assert!(owner.detach().is_err());
    assert!(CLOSE_BEFORE_ENABLE.acquire(|slot| slot.is_none()).unwrap());
    closing.finish();
    unsafe { flat_funding.finish() };
    dma_physical.release().unwrap();
    assert!(
        cell_authority::root(supply, &object, dma_physical.pend_id())
            .reclaim(Fast)
            .is_err()
    );
    let mut cursor = CELL_RETURN.closed_accesses(cell).unwrap();
    let accepted = (0..2).find_map(|_| match cursor.advance(Fast).unwrap() {
        grip::Step::More => None,
        grip::Step::Found(original) => Some(original),
        _ => panic!("original DMA registration"),
    });
    let (consumer, access) = accepted.unwrap();
    assert_eq!(access, write);
    Access::accept_closed_access(owner.active.as_ref(), &mut cursor, consumer, access, Fast)
        .unwrap();
    for _ in 0..8 {
        assert_eq!(owner.advance_revocation(&sweep), Ok(false));
    }
    assert_eq!(owner.original(), Some(write));
    let mut material = None;
    assert_eq!(
        unsafe { CELL_RETURN.retire(cell, &mut material, Fast) },
        Err(Error::Access)
    );
    assert!(material.is_none());
    // Hold only delays the drain witness. The EDU driver still reads the
    // real command register, and only RUN clearing can complete its transfer.
    HOLD.store(false, Ordering::Release);
    complete(ticks, || {
        owner.advance_revocation(&sweep).unwrap().then_some(())
    });
    assert_eq!(owner.advance(write), Ok(true));
    assert_eq!(owner.advance(write), Ok(true));
    assert_eq!(owner.hardware.as_mut().unwrap().0.enabled(), Ok(false));
    assert_eq!(acknowledgement, Some(false));
    assert_eq!(COMMANDS.load(Ordering::Relaxed), 3);
    assert!((0..=2).any(|_| match cursor.advance(Fast).unwrap() {
        grip::Step::End => true,
        grip::Step::More => false,
        _ => panic!("retired DMA still appears active"),
    }));
    cell_authority::root(supply, &object, dma_physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = CELL_OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    assert!(core::ptr::eq(
        custody.placed_return().unwrap(),
        &CELL_RETURN
    ));
    returned.retire(Fast).unwrap();
    direct_control::finish(
        dma_control,
        &DMA_OBJECT,
        controls,
        &[permit.pend_id(), expired.pend_id()],
    );
    unsafe { control_funding.finish() };
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    unsafe { CELL_RETURN.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let refunded = receipt.finish(Fast).unwrap();
    assert_eq!(refunded.allocation, allocation);
    assert_eq!(refunded.physical, memory::extent(DATA, DATA + PAGE));
    receipt.acknowledge().unwrap();
    unsafe { funding.finish() };
    assert_eq!(allowance.balance(), Ok(original));
    // Retire the unconsumed result before returning the original controls.
    assert!(owner.detach().is_err());
    owner.forget(write).unwrap();
    let (mut function, mut driver) = owner.detach().unwrap();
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
    metal::boot::treaty::write(observation);
    metal::boot::treaty::write(
        "PASS direct-pci-dma no-iommu=1 from-ram=1 to-ram=1 wrong-range=1 wrong-direction=1 wrong-audience=1 closed-grant=1 capacity=1 delayed-drain=1 unknown-ack=1 revoke-settled=1 no-replay=1 ecam-returned=1 original-refund=1\n",
    );
}
