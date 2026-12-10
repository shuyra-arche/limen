//! Native x86_64 runtime admission and ordered GDT/TSS/IDT installation.

use core::{
    arch::asm,
    mem::{MaybeUninit, size_of},
    ptr,
    sync::atomic::Ordering,
};

use crate::metal::processor::{
    description::x86_64::{
        descriptor::{Descriptor, Gate, IDT_ENTRIES, TaskState, long_kernel_code, task_descriptor},
        status,
    },
    execution::{
        runtime::{InstallError, RuntimeTrap},
        terminal::Terminal,
    },
    executor::{local, x86_64::entry as machine},
    treaty::{
        ProcessorId,
        entry::{EntryControl, RuntimeInstallation},
    },
};

use super::super::{profile::Observation, terminal};
use super::{
    capture::vector,
    material::{GDT_ENTRIES, Layout, Material},
    user,
};

const FIRST_EXTERNAL: u8 = 32;
const IRQ_IST: u8 = 1;
const NMI_IST: u8 = 2;
const DOUBLE_FAULT_IST: u8 = 3;
const TERMINAL_IST: u8 = 4;
const USER_IST: u8 = 5;
const NMI: u8 = 2;
const DOUBLE_FAULT: u8 = 8;

impl RuntimeTrap {
    pub(in crate::metal::processor) fn stop_ready(&self) -> bool {
        profile_ready() && self.ordinary_context()
    }

    pub(in crate::metal::processor) fn ordinary_context(&self) -> bool {
        self.material.matches() && !self.material.on_exception_stack(local::stack_pointer())
    }

    pub(in crate::metal::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed == self.ordinary_entry() && self.material.matches() && masked()
    }

    /// Verify the original entry and exact vector in an ordinary masked window.
    pub(in crate::metal) fn idle_entry(
        processor: ProcessorId,
        vector: u8,
    ) -> Option<&'static Self> {
        let local = local::ordinary_local()?;
        let runtime = local.runtime()?;
        (local.identity() == processor && runtime.material.vector == vector && masked())
            .then_some(runtime)
    }
}

// The original GDT/IDT and executable mappings stay resident. Material
// rejects only before LGDT/LTR and retains its native terminal path after
// a partial hardware effect.
unsafe impl RuntimeInstallation for RuntimeTrap {
    type Controls = machine::Entry;

    fn qualified(&self) -> bool {
        let early = terminal::idt();
        let expected = machine::Entry {
            base: early.base,
            limit: early.limit,
        };
        self.material.vector >= FIRST_EXTERNAL
            && machine::Native::observe() == Some(expected)
            && profile_ready()
    }

    fn required(&self) -> Self::Controls {
        self.material.entry()
    }

    unsafe fn apply(&'static self) -> Result<(), InstallError> {
        unsafe {
            self.material
                .install(vector as *const () as usize, terminal::vector_address)
        }
    }

    fn observe(&self) -> Option<Self::Controls> {
        let observed = machine::Native::observe()?;
        self.ordinary_context().then_some(observed)
    }
}

fn masked() -> bool {
    let flags: usize;
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    status::Flags::from_bits(flags).interrupts_masked()
}

fn profile_ready() -> bool {
    Observation::read().is_some_and(|profile| {
        !profile.flags.nested_task() && !profile.flags.virtual_8086() && profile.ready()
    })
}

impl Layout {
    fn prepare(user: bool) -> Option<(Self, Descriptor)> {
        let flags: usize;
        unsafe { asm!("pushfq", "pop {}", out(reg) flags) };
        let code = machine::current_code();
        if !status::Flags::from_bits(flags).interrupts_masked() || code < 8 || code & 7 != 0 {
            return None;
        }

        let descriptor = machine::current_gdt();
        let bytes = usize::from(descriptor.limit) + 1;
        if !bytes.is_multiple_of(size_of::<u64>())
            || usize::from(code) + size_of::<u64>() > bytes
            || bytes + (2 + 2 * usize::from(user)) * size_of::<u64>()
                > GDT_ENTRIES * size_of::<u64>()
            || descriptor.base == 0
            || descriptor.base.checked_add(bytes).is_none()
        {
            return None;
        }

        Some((
            Self {
                code,
                task: bytes as u16,
                user,
            },
            descriptor,
        ))
    }
}

impl Material {
    /// # Safety
    ///
    /// The caller exclusively installs these resident tables on their
    /// admitted PE while ordinary interrupts are masked. The old IDT and
    /// GDT remain valid. The old GDT's full reported extent is readable and
    /// stable and does not overlap these tables. The selectors in the old
    /// IDT remain valid in its copy. The old GDT stays reserved and mapped
    /// for any later minor startup. All gate targets and the new tables
    /// and stacks stay resident while the machine may use them.
    pub(super) unsafe fn install(
        &'static self,
        irq_entry: usize,
        fallback: impl Fn(u8) -> usize,
    ) -> Result<(), InstallError> {
        if self.vector < 32 || irq_entry == 0 {
            return Err(InstallError::Context);
        }
        if self.published.load(Ordering::Acquire) {
            return Err(InstallError::Occupied);
        }
        let (layout, previous) =
            Layout::prepare(self.user_stack.is_some()).ok_or(InstallError::Context)?;
        let entry = self.entry();
        let gdt = self.gdt.get().cast::<u64>();
        let idt = self.idt.get().cast::<Gate>();
        let task = self.task.get().cast::<TaskState>();
        let task_slot = usize::from(layout.task) / size_of::<u64>();
        let original = ptr::with_exposed_provenance::<u8>(previous.base);

        unsafe {
            ptr::copy_nonoverlapping(original, gdt.cast::<u8>(), usize::from(layout.task));
        }
        let code = unsafe { gdt.add(usize::from(layout.code) / size_of::<u64>()).read() };
        if !long_kernel_code(code) {
            return Err(InstallError::Context);
        }
        for index in 0..IDT_ENTRIES {
            let vector = index as u8;
            let (address, ist) = match vector {
                vector if vector == self.vector => (irq_entry, IRQ_IST),
                NMI => (fallback(vector), NMI_IST),
                DOUBLE_FAULT => (fallback(vector), DOUBLE_FAULT_IST),
                0..32 if layout.user && vector != 18 => (user::fault_vector(vector), USER_IST),
                _ => (fallback(vector), TERMINAL_IST),
            };
            if address == 0 {
                return Err(InstallError::Context);
            }
            unsafe {
                idt.add(index)
                    .write(Gate::interrupt(address, layout.code, ist))
            };
        }

        let mut stacks = [0; 7];
        stacks[usize::from(IRQ_IST - 1)] = self.irq.top() as u64;
        stacks[usize::from(NMI_IST - 1)] = self.nmi.top() as u64;
        stacks[usize::from(DOUBLE_FAULT_IST - 1)] = self.double_fault.top() as u64;
        stacks[usize::from(TERMINAL_IST - 1)] = self.terminal.top() as u64;
        if let Some(stack) = self.user_stack {
            stacks[usize::from(USER_IST - 1)] = (stack.top() - user::ANCHOR_BYTES) as u64;
        }
        let [task_low, task_high] = task_descriptor(task.expose_provenance());
        unsafe {
            task.write(TaskState::kernel(stacks));
            gdt.add(task_slot).write(task_low);
            gdt.add(task_slot + 1).write(task_high);
            if layout.user {
                // Flat present, accessed DPL-3 segments. CS.L and SS.B
                // describe the native 64-bit entry returned by IRETQ.
                gdt.add(task_slot + 2).write(0x00af_fb00_0000_ffff);
                gdt.add(task_slot + 3).write(0x00cf_f300_0000_ffff);
            }
        }
        let gdtr = Descriptor {
            base: gdt.expose_provenance(),
            limit: layout.active_gdt_limit(),
        };
        let idtr = Descriptor {
            base: idt.expose_provenance(),
            limit: entry.limit,
        };

        // Existing gates still use their original code selector, preserved
        // in the complete GDT copy. It is valid while LTR takes effect.
        unsafe {
            asm!(
                "lgdt [{table}]",
                "ltr {task:x}",
                table = in(reg) &gdtr,
                task = in(reg) layout.task,
                options(nostack, preserves_flags),
            );
        }
        if !self.matches_gdt(layout) {
            installation_failed();
        }
        // Every new gate has a live IST backed by the loaded TSS.
        unsafe { asm!("lidt [{}]", in(reg) &idtr, options(nostack, preserves_flags)) };
        if machine::Native::observe() != Some(entry) {
            installation_failed();
        }
        unsafe { self.layout.get().write(MaybeUninit::new(layout)) };
        self.published.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn matches_gdt(&self, layout: Layout) -> bool {
        let task: u16;
        unsafe { asm!("str {:x}", out(reg) task, options(nostack, nomem, preserves_flags)) };
        let descriptor = machine::current_gdt();
        if descriptor.base != self.gdt.get().addr()
            || descriptor.limit != layout.active_gdt_limit()
            || task != layout.task
            || machine::current_code() != layout.code
        {
            return false;
        }
        let slot = usize::from(task) / size_of::<u64>();
        let gdt = self.gdt.get().cast::<u64>();
        let [low, high] = task_descriptor(self.task.get().addr());
        // LTR marks the loaded 64-bit available TSS descriptor busy.
        let busy = low | (1 << 41);
        unsafe {
            gdt.add(slot).read_volatile() == busy && gdt.add(slot + 1).read_volatile() == high
        }
    }
}

fn installation_failed() -> ! {
    Terminal::early().reject(format_args!("FAIL Limen runtime interrupt tables\n"))
}
