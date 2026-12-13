//! Resident native descriptor tables, exception stacks and confirmed layout.

use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::processor::{
    execution::runtime::{Entry, RuntimeTrap},
    executor::backend::entry as machine,
    treaty::Stack,
};

use super::super::execution;
use crate::processor::execution::x86_64::{InstalledTables as Layout, RuntimeTables, TableStorage};
use crate::processor::treaty::stack::TRAP as IRQ_BYTES;
const EMERGENCY_BYTES: usize = 4096;

#[repr(C)]
pub(in crate::processor::execution) struct Material {
    pub(super) irq: Stack<IRQ_BYTES>,
    pub(super) nmi: Stack<EMERGENCY_BYTES>,
    pub(super) double_fault: Stack<EMERGENCY_BYTES>,
    pub(super) terminal: Stack<EMERGENCY_BYTES>,
    storage: UnsafeCell<MaybeUninit<TableStorage>>,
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
            storage: UnsafeCell::new(MaybeUninit::uninit()),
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
        let descriptor = (execution().runtime_idt)(self.storage.get().cast());
        machine::Entry {
            base: descriptor.base,
            limit: descriptor.limit,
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
        self.layout()
            .is_some_and(|layout| unsafe { (execution().matches_tables)(&self.tables(), layout) })
    }

    pub(super) fn tables(&self) -> RuntimeTables {
        RuntimeTables {
            storage: self.storage.get().cast(),
            irq: self.irq.top(),
            nmi: self.nmi.top(),
            double_fault: self.double_fault.top(),
            terminal: self.terminal.top(),
            user: self.user_stack.map(|s| s.top()),
            vector: self.vector,
        }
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

    pub(in crate::processor) fn stack(&self) -> Range<usize> {
        self.material.stack()
    }
}
