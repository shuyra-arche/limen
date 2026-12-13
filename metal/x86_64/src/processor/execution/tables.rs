//! Prepare and install the resident long-mode tables in hardware order.
use super::LongModeExecution as Native;
use crate::processor::{startup::LIMEN_X86_STARTUP, terminal::LIMEN_X86_TERMINAL};
use core::ptr;
use metal::processor::{
    description::x86_64::status,
    entry::x86_64::{Descriptor, Gate, IDT_ENTRIES, TaskState},
    execution::x86_64::{InstalledTables, RuntimeTables, TableStorage, USER_ANCHOR_BYTES},
};

const IRQ_IST: u8 = 1;
const NMI_IST: u8 = 2;
const DOUBLE_FAULT_IST: u8 = 3;
const TERMINAL_IST: u8 = 4;
const USER_IST: u8 = 5;
const NMI: u8 = 2;
const DOUBLE_FAULT: u8 = 8;

const GDT_ENTRIES: usize = 512;
type Gates = [Gate; IDT_ENTRIES];

/// An IST can interrupt SWAPGS. Hardware entry locates the original
/// panic claim immediately after the gates through the installed IDTR.
#[repr(C)]
struct Tables {
    task: TaskState,
    gdt: [u64; GDT_ENTRIES],
    idt: Gates,
    panic_word: usize,
}

const _: () = {
    assert!(size_of::<Tables>() == size_of::<TableStorage>());
    assert!(align_of::<Tables>() == align_of::<TableStorage>());
    assert!(
        core::mem::offset_of!(Tables, panic_word)
            == core::mem::offset_of!(Tables, idt) + size_of::<Gates>()
    );
};

static mut EARLY: core::mem::MaybeUninit<Gates> = core::mem::MaybeUninit::uninit();
const LIMIT: u16 = (size_of::<Gates>() - 1) as u16;
pub(super) fn external(vector: u8) -> bool {
    vector >= 32
}
pub(super) fn early() -> Descriptor {
    Descriptor {
        limit: LIMIT,
        base: (&raw const EARLY).addr(),
    }
}
pub(super) fn entry(storage: *mut TableStorage) -> Descriptor {
    Descriptor {
        limit: LIMIT,
        base: storage.addr() + core::mem::offset_of!(Tables, idt),
    }
}

pub(super) unsafe fn initialize() {
    let slots = (&raw mut EARLY).cast::<Gates>();
    let terminal = unsafe { &LIMEN_X86_TERMINAL };
    let selector = unsafe { (LIMEN_X86_STARTUP.code)() };
    for index in 0..IDT_ENTRIES {
        let address = terminal.vector_address(index as u8);
        unsafe {
            slots
                .cast::<metal::processor::entry::x86_64::Gate>()
                .add(index)
                .write((terminal.gate)(address, selector, 0))
        };
    }
}

fn prepare(user: bool) -> Option<(InstalledTables, Descriptor)> {
    let flags = crate::processor::flags();
    let code = unsafe { (LIMEN_X86_STARTUP.code)() };
    if !status::Flags::from_bits(flags).interrupts_masked() || code < 8 || code & 7 != 0 {
        return None;
    }

    let descriptor = unsafe { (LIMEN_X86_STARTUP.gdt)() };
    let bytes = usize::from(descriptor.limit) + 1;
    if !bytes.is_multiple_of(size_of::<u64>())
        || usize::from(code) + size_of::<u64>() > bytes
        || bytes + (2 + 2 * usize::from(user)) * size_of::<u64>() > GDT_ENTRIES * size_of::<u64>()
        || descriptor.base == 0
        || descriptor.base.checked_add(bytes).is_none()
    {
        return None;
    }

    let task = bytes as u16;
    Some((
        InstalledTables {
            code,
            task,
            user: user.then_some((task + 16 + 3, task + 24 + 3)),
            limit: task + ((2 + 2 * usize::from(user)) * size_of::<u64>() - 1) as u16,
        },
        descriptor,
    ))
}

pub(super) unsafe fn install(
    tables: &RuntimeTables,
    panic_word: usize,
    failed: fn() -> !,
) -> Option<InstalledTables> {
    let terminal = unsafe { &LIMEN_X86_TERMINAL };
    let irq_entry = super::irq::vector as *const () as usize;
    if !external(tables.vector) || irq_entry == 0 {
        return None;
    }
    let (layout, previous) = prepare(tables.user.is_some())?;
    // Project into the original resident bytes without forming a reference
    // to uninitialized descriptor slots or to the hardware-updated GDT.
    let storage = tables.storage.cast::<Tables>();
    let gdt = unsafe { (&raw mut (*storage).gdt).cast::<u64>() };
    let idt = unsafe { (&raw mut (*storage).idt).cast::<Gate>() };
    let task = unsafe { &raw mut (*storage).task };
    unsafe { (&raw mut (*storage).panic_word).write(panic_word) };
    let task_slot = usize::from(layout.task) / size_of::<u64>();
    let original = ptr::with_exposed_provenance::<u8>(previous.base);

    unsafe {
        ptr::copy_nonoverlapping(original, gdt.cast::<u8>(), usize::from(layout.task));
    }
    let code = unsafe { gdt.add(usize::from(layout.code) / size_of::<u64>()).read() };
    if !(terminal.long_kernel_code)(code) {
        return None;
    }
    for index in 0..IDT_ENTRIES {
        let vector = index as u8;
        let (address, ist) = match vector {
            vector if vector == tables.vector => (irq_entry, IRQ_IST),
            NMI => (crate::processor::terminal::runtime_vector(vector), NMI_IST),
            DOUBLE_FAULT => (
                crate::processor::terminal::runtime_vector(vector),
                DOUBLE_FAULT_IST,
            ),
            0..32 if layout.user.is_some() && vector != 18 => {
                (Native::user_fault_vector(vector), USER_IST)
            }
            _ => (
                crate::processor::terminal::runtime_vector(vector),
                TERMINAL_IST,
            ),
        };
        if address == 0 {
            return None;
        }
        unsafe {
            idt.add(index)
                .write((terminal.gate)(address, layout.code, ist))
        };
    }

    let mut stacks = [0; 7];
    stacks[usize::from(IRQ_IST - 1)] = tables.irq as u64;
    stacks[usize::from(NMI_IST - 1)] = tables.nmi as u64;
    stacks[usize::from(DOUBLE_FAULT_IST - 1)] = tables.double_fault as u64;
    stacks[usize::from(TERMINAL_IST - 1)] = tables.terminal as u64;
    if let Some(stack) = tables.user {
        stacks[usize::from(USER_IST - 1)] = (stack - USER_ANCHOR_BYTES) as u64;
    }
    let [task_low, task_high] = (terminal.task_descriptor)(task.expose_provenance(), false);
    unsafe {
        task.write((terminal.task_state)(stacks));
        gdt.add(task_slot).write(task_low);
        gdt.add(task_slot + 1).write(task_high);
        if layout.user.is_some() {
            // Flat present, accessed DPL-3 segments. CS.L and SS.B
            // describe the native 64-bit entry returned by IRETQ.
            gdt.add(task_slot + 2).write(terminal.user_segments[0]);
            gdt.add(task_slot + 3).write(terminal.user_segments[1]);
        }
    }
    let gdtr = Descriptor {
        base: gdt.expose_provenance(),
        limit: layout.limit,
    };
    let idtr = Descriptor {
        base: idt.expose_provenance(),
        limit: LIMIT,
    };

    // Existing gates still use their original code selector, preserved
    // in the complete GDT copy. It is valid while LTR takes effect.
    unsafe { Native::install_task(gdtr, layout.task) };
    if !unsafe { matches(tables, layout) } {
        failed();
    }
    // Every new gate has a live IST backed by the loaded TSS.
    unsafe { (terminal.load_idt)(idtr) };
    let actual = unsafe { (LIMEN_X86_STARTUP.idt)() };
    if actual.base != idtr.base
        || actual.limit != idtr.limit
        || !status::CodeSelector::from_bits(unsafe { (LIMEN_X86_STARTUP.code)() }).ring_zero()
    {
        failed();
    }

    Some(layout)
}

pub(super) unsafe fn matches(tables: &RuntimeTables, layout: InstalledTables) -> bool {
    let terminal = unsafe { &LIMEN_X86_TERMINAL };
    let task = Native::task_selector();
    let descriptor = unsafe { (LIMEN_X86_STARTUP.gdt)() };
    let storage = tables.storage.cast::<Tables>();
    let gdt = unsafe { (&raw const (*storage).gdt).cast::<u64>() };
    let state = unsafe { &raw const (*storage).task };
    if descriptor.base != gdt.addr()
        || descriptor.limit != layout.limit
        || task != layout.task
        || unsafe { (LIMEN_X86_STARTUP.code)() } != layout.code
    {
        return false;
    }
    let slot = usize::from(task) / size_of::<u64>();
    let [busy, high] = (terminal.task_descriptor)(state.addr(), true);
    // LTR marks the loaded 64-bit available TSS descriptor busy.

    unsafe { gdt.add(slot).read_volatile() == busy && gdt.add(slot + 1).read_volatile() == high }
}
