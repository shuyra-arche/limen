//! Resident native descriptor tables, exception stacks and confirmed layout.

use core::{
    cell::UnsafeCell,
    mem::{MaybeUninit, size_of},
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::metal::processor::{
    description::x86_64::descriptor::{Gate, IDT_ENTRIES, TaskState},
    execution::runtime::{Entry, RuntimeTrap},
    executor::x86_64::entry as machine,
    treaty::Stack,
};

pub(super) const GDT_ENTRIES: usize = 512;
const IRQ_BYTES: usize = 16 * 1024;
const EMERGENCY_BYTES: usize = 4096;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub(super) code: u16,
    pub(super) task: u16,
    pub(super) user: bool,
}

impl Layout {
    pub(super) fn active_gdt_limit(self) -> u16 {
        self.task + ((2 + 2 * usize::from(self.user)) * size_of::<u64>() - 1) as u16
    }

    pub(super) fn user_selectors(self) -> (u16, u16) {
        (self.task + 16 + 3, self.task + 24 + 3)
    }
}

pub(in crate::metal::processor::execution) struct Material {
    pub(super) irq: Stack<IRQ_BYTES>,
    pub(super) nmi: Stack<EMERGENCY_BYTES>,
    pub(super) double_fault: Stack<EMERGENCY_BYTES>,
    pub(super) terminal: Stack<EMERGENCY_BYTES>,
    pub(super) task: UnsafeCell<MaybeUninit<TaskState>>,
    pub(super) gdt: UnsafeCell<MaybeUninit<[u64; GDT_ENTRIES]>>,
    pub(super) idt: UnsafeCell<MaybeUninit<[Gate; IDT_ENTRIES]>>,
    pub(super) layout: UnsafeCell<MaybeUninit<Layout>>,
    pub(super) published: AtomicBool,
    pub(super) vector: u8,
    pub(super) user_stack: Option<&'static Stack<{ 16 * 1024 }>>,
}

// The admitted PE initializes the tables once. Readback checks inspect
// the immutable layout only after publication. The CPU owns hardware
// writes to the GDT's access and busy bits.
unsafe impl Sync for Material {}

impl Material {
    pub(super) const fn new(vector: u8) -> Self {
        Self {
            irq: Stack::new(),
            nmi: Stack::new(),
            double_fault: Stack::new(),
            terminal: Stack::new(),
            task: UnsafeCell::new(MaybeUninit::uninit()),
            gdt: UnsafeCell::new(MaybeUninit::uninit()),
            idt: UnsafeCell::new(MaybeUninit::uninit()),
            layout: UnsafeCell::new(MaybeUninit::uninit()),
            published: AtomicBool::new(false),
            vector,
            user_stack: None,
        }
    }

    pub(super) fn stack(&self) -> Range<usize> {
        self.irq.range()
    }

    pub(super) fn entry(&self) -> machine::Entry {
        machine::Entry {
            base: self.idt.get().addr(),
            limit: (size_of::<[Gate; IDT_ENTRIES]>() - 1) as u16,
        }
    }

    pub(super) fn on_exception_stack(&self, sp: usize) -> bool {
        self.user_stack
            .is_some_and(|stack| stack.range().contains(&sp))
            || [
                self.stack(),
                self.nmi.range(),
                self.double_fault.range(),
                self.terminal.range(),
            ]
            .iter()
            .any(|stack| stack.contains(&sp))
    }

    pub(super) fn matches(&self) -> bool {
        self.layout().is_some_and(|layout| self.matches_gdt(layout))
    }

    pub(super) fn layout(&self) -> Option<Layout> {
        self.published
            .load(Ordering::Acquire)
            .then(|| unsafe { (*self.layout.get()).assume_init_read() })
    }
}

impl RuntimeTrap {
    pub const fn new(vector: u8, entry: Entry) -> Self {
        Self::from_material(Material::new(vector), entry)
    }

    /// Supply a private IST for bounded integer User calls. The caller of
    /// `install` keeps this stack exclusive to the admitted processor.
    pub const fn with_user(vector: u8, entry: Entry, stack: &'static Stack<{ 16 * 1024 }>) -> Self {
        Self::from_material(
            Material {
                user_stack: Some(stack),
                ..Material::new(vector)
            },
            entry,
        )
    }

    pub(in crate::metal::processor) fn stack(&self) -> Range<usize> {
        self.material.stack()
    }
}
