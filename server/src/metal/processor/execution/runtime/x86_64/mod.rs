//! Same-level x86_64 interrupt entry with independently supplied IST stacks.

mod tables;

use core::{
    arch::{
        asm, naked_asm,
        x86_64::{__cpuid, __cpuid_count},
    },
    mem::{offset_of, size_of},
    ops::Range,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::metal::{
    interrupt::treaty::TimerReceipt,
    processor::{
        description::x86_64::status,
        execution::cooperative::Context,
        executor::{local, x86_64::entry as machine},
        treaty::{ProcessorId, entry::EntryControl},
    },
};

use super::{
    super::{
        cooperative::x86_64::{Saved, switch},
        profile::x86_64::{StateControl, base_xcr0},
        terminal::{Terminal, x86_64 as terminal},
    },
    Capture, Entry, InstallError, Interrupt,
};
use tables::Tables;

const FIRST_EXTERNAL: u8 = 32;
const CET: usize = 1 << 23;
const NESTED_TASK: usize = 1 << 14;
const VIRTUAL_8086: usize = 1 << 17;
const FXSAVE_BYTES: usize = 512;
const TRAP_FLAG: usize = 1 << 8;
const DISPATCHER_FLAGS: usize = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 16);
static INITIAL_MXCSR: u32 = 0x1f80;

#[cfg(target_feature = "avx")]
compile_error!("x86_64 runtime IRQ currently requires the base x87/SSE profile");

/// Permanent per-Executor tables, independent stacks and a fixed IRQ handler.
pub struct RuntimeTrap {
    tables: Tables,
    occupied: AtomicBool,
    vector: u8,
    entry: Entry,
}

impl RuntimeTrap {
    pub const fn new(vector: u8, entry: Entry) -> Self {
        Self {
            tables: Tables::new(),
            occupied: AtomicBool::new(false),
            vector,
            entry,
        }
    }

    /// Replace the early IDT after establishing the TSS and independent stacks.
    ///
    /// # Safety
    ///
    /// The caller owns the local controls and original entry, including the
    /// source GDT whose mapping continues for native launch. The new code and
    /// material must remain mapped and resident. Preserve CPL0, base x87/SSE
    /// state, CET disabled and the trusted GS base. Begin masked. Before
    /// enabling delivery, provision exclusive reception for the real selected
    /// source. The handler keeps ordinary interrupts masked, fits the IRQ
    /// stack and settles or preserves the original obligations before return.
    pub unsafe fn install(&'static self) -> Result<(), InstallError> {
        let local = local::ordinary_local().ok_or(InstallError::Context)?;
        if local.runtime().is_some() {
            return Err(InstallError::Occupied);
        }
        let early = terminal::idt();
        let expected = machine::Entry {
            base: early.base,
            limit: early.limit,
        };
        if self.vector < FIRST_EXTERNAL
            || machine::Native::observe() != Some(expected)
            || !profile_ready()
        {
            return Err(InstallError::Context);
        }
        let protection = unsafe { local.acquire_protection() };
        if !protection.is_outer() {
            return Err(InstallError::Context);
        }
        if self.occupied.swap(true, Ordering::AcqRel) {
            return Err(InstallError::Occupied);
        }
        let result = unsafe {
            self.tables.install(
                self.vector,
                vector as *const () as usize,
                terminal::vector_address,
            )
        };
        if let Err(error) = result {
            // The table owner returns ordinary failure only before lgdt/ltr.
            self.occupied.store(false, Ordering::Release);
            return Err(error);
        }
        if machine::Native::observe() != Some(self.ordinary_entry()) || !self.ordinary_context() {
            Terminal::early().reject(format_args!("FAIL Limen runtime IRQ installation\n"));
        }
        local.publish_runtime(self);
        Ok(())
    }

    pub(in crate::metal::processor) fn ordinary_entry(&self) -> machine::Entry {
        self.tables.entry()
    }

    pub(in crate::metal::processor) fn stop_ready(&self) -> bool {
        profile_ready() && self.ordinary_context()
    }

    pub(in crate::metal::processor) fn ordinary_context(&self) -> bool {
        self.tables.matches() && !self.tables.on_exception_stack(local::stack_pointer())
    }

    pub(in crate::metal::processor) fn interrupt_context(&self, observed: machine::Entry) -> bool {
        observed == self.ordinary_entry() && self.tables.matches() && masked()
    }

    pub(in crate::metal::processor) fn stack(&self) -> Range<usize> {
        self.tables.stack()
    }

    pub(in crate::metal::processor) fn original_launch(
        &self,
    ) -> Option<(machine::Descriptor, u16)> {
        self.tables.original_launch()
    }

    /// Verify the original entry and exact vector in an ordinary masked window.
    pub(in crate::metal) fn idle_entry(
        processor: ProcessorId,
        vector: u8,
    ) -> Option<&'static Self> {
        let local = local::ordinary_local()?;
        let runtime = local.runtime()?;
        (local.identity() == processor && runtime.vector == vector && masked()).then_some(runtime)
    }
}

fn masked() -> bool {
    let flags: usize;
    unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    status::interrupts_masked(flags)
}

fn profile_ready() -> bool {
    let features = __cpuid(1);
    let (cr0, cr4, flags): (usize, usize, usize);
    unsafe {
        asm!("mov {}, cr0", "mov {}, cr4", "pushfq", "pop {}",
            out(reg) cr0, out(reg) cr4, out(reg) flags);
    }
    if !status::paging(cr0)
        || !status::interrupts_masked(flags)
        || flags & (NESTED_TASK | VIRTUAL_8086) != 0
        || cr4 & CET != 0
    {
        return false;
    }
    match StateControl::from_registers(features.edx, features.ecx, cr0, cr4) {
        None => false,
        Some(StateControl::Legacy) => true,
        Some(StateControl::Xcr0) => {
            let (low, high): (u32, u32);
            unsafe {
                asm!("xgetbv", in("ecx") 0u32, out("eax") low, out("edx") high,
                    options(nomem, nostack, preserves_flags));
            }
            if !base_xcr0(u64::from(high) << 32 | u64::from(low)) {
                return false;
            }
            // XSAVES can add supervisor state outside XCR0.
            __cpuid_count(0x0d, 1).eax & (1 << 3) == 0 || supervisor_state_empty()
        }
    }
}

fn supervisor_state_empty() -> bool {
    const IA32_XSS: u32 = 0xda0;
    let (low, high): (u32, u32);
    unsafe {
        asm!("rdmsr", in("ecx") IA32_XSS, out("eax") low, out("edx") high,
            options(nomem, nostack, preserves_flags));
    }
    low == 0 && high == 0
}

/// The live original frame and installed vector relation.
pub(super) struct Native<'frame> {
    runtime: &'static RuntimeTrap,
    frame: &'frame mut Frame,
    returning: &'frame mut Option<Return>,
}

struct Return {
    dispatcher: &'static Context,
    retain: Option<&'static Context>,
}

impl Interrupt<'_> {
    pub fn vector(&self) -> u8 {
        self._native.runtime.vector
    }

    pub(in crate::metal) fn is_current(&self) -> bool {
        local::interrupt_local().is_some_and(|(processor, runtime)| {
            processor == self.processor() && core::ptr::eq(runtime, self._native.runtime)
        })
    }
}

/// Request a single return after the original timer receiver accepted the
/// live vector. Only the common execution owner can supply the continuation.
pub(in crate::metal::processor) fn request_return(
    receipt: TimerReceipt<'_>,
    span: &Range<usize>,
    dispatcher: &'static Context,
    retain: Option<&'static Context>,
) -> bool {
    let irq = receipt.into_interrupt();
    if !irq.is_current() || !irq._native.frame.valid_for(span) || irq._native.returning.is_some() {
        return false;
    }
    *irq._native.returning = Some(Return { dispatcher, retain });
    true
}

// The original aligned FXSAVE image, pushed integer slots and five machine
// words share the same layout in the IRQ stack and retained suspension.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Frame {
    floating: [u8; FXSAVE_BYTES],
    registers: [usize; 15],
    rip: usize,
    cs: usize,
    flags: usize,
    rsp: usize,
    ss: usize,
}

const _: () = {
    assert!(offset_of!(Frame, registers) == FXSAVE_BYTES);
    assert!(size_of::<Frame>() == FXSAVE_BYTES + 20 * size_of::<usize>());
};

impl Frame {
    fn valid_for(&self, span: &Range<usize>) -> bool {
        status::kernel_selector(self.cs as u16)
            && self.flags & (NESTED_TASK | VIRTUAL_8086 | TRAP_FLAG) == 0
            && self.rsp != 0
            && span.contains(&self.rip)
    }
}

/// The complete base x87/SSE and integer state of the original Unit.
pub(in crate::metal::processor) struct Suspension {
    processor: ProcessorId,
    frame: Frame,
}

impl Suspension {
    pub(in crate::metal::processor) fn valid_for(
        &self,
        processor: ProcessorId,
        span: &Range<usize>,
    ) -> bool {
        self.processor == processor && self.frame.valid_for(span)
    }

    /// The new dispatcher remains live across this call. The native switch
    /// jumps directly to the original frame restore without writing the
    /// suspended Unit's stack.
    pub(in crate::metal::processor) unsafe fn resume(&self, dispatcher: &Context) {
        let incoming = Saved::frame_entry(self.frame.rsp, enter_frame);
        unsafe {
            switch(
                dispatcher.saved.get(),
                &incoming,
                core::ptr::from_ref(&self.frame).cast(),
            )
        };
    }
}

extern "sysv64" fn dispatch(frame: &mut Frame) {
    let Some((processor, runtime)) = local::interrupt_local() else {
        Terminal::early().reject(format_args!("FAIL Limen IRQ on an unadmitted entry\n"));
    };
    if !status::kernel_selector(frame.cs as u16) || frame.flags & (NESTED_TASK | VIRTUAL_8086) != 0
    {
        Terminal::early().reject(format_args!("FAIL Limen IRQ cannot return to this frame\n"));
    }
    let mut returning = None;
    let native = Native {
        runtime,
        frame,
        returning: &mut returning,
    };
    runtime
        .entry
        .handle(Capture::Interrupt(Interrupt::new(processor, native)));
    if let Some(Return { dispatcher, retain }) = returning {
        if let Some(context) = retain {
            let suspension = unsafe { &mut *context.suspension.get() };
            assert!(suspension.is_none());
            *suspension = Some(Suspension {
                processor,
                frame: *frame,
            });
        }
        let saved = unsafe { &*dispatcher.saved.get() };
        frame.rip = saved.return_address(&mut frame.registers, &mut frame.floating, &mut frame.rsp);
        frame.flags &= !DISPATCHER_FLAGS;
    }
}

#[unsafe(naked)]
unsafe extern "sysv64" fn vector() -> ! {
    naked_asm!(
        // The interrupt gate clears IF. IST provides the IRQ stack and
        // hardware supplies the five-word frame including original SS:RSP.
        "push rax",
        "push rcx",
        "push rdx",
        "push rbx",
        "push rbp",
        "push rsi",
        "push rdi",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "push r12",
        "push r13",
        "push r14",
        "push r15",
        "sub rsp, {fxsave}",
        // FXSAVE does not initialize every reserved byte. Initialize the
        // complete memory image before it is borrowed as a Rust Frame.
        "cld",
        "mov rdi, rsp",
        "xor eax, eax",
        "mov ecx, {words}",
        "rep stosq",
        "fxsave64 [rsp]",
        "fninit",
        "ldmxcsr [rip + {initial_mxcsr}]",
        "cld",
        "mov rdi, rsp",
        "call {dispatch}",
        "mov rcx, rsp",
        "jmp {enter_frame}",
        fxsave = const FXSAVE_BYTES,
        words = const FXSAVE_BYTES / size_of::<usize>(),
        initial_mxcsr = sym INITIAL_MXCSR,
        dispatch = sym dispatch,
        enter_frame = sym enter_frame,
    );
}

/// Both an IRQ return and a retained-frame resume enter with the exact
/// aligned image in RCX. IRETQ restores the original SS:RSP and flags.
#[unsafe(naked)]
extern "win64" fn enter_frame(_frame: *const ()) -> ! {
    naked_asm!(
        "mov rsp, rcx",
        "fxrstor64 [rsp]",
        "add rsp, {fxsave}",
        "pop r15",
        "pop r14",
        "pop r13",
        "pop r12",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdi",
        "pop rsi",
        "pop rbp",
        "pop rbx",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "iretq",
        fxsave = const FXSAVE_BYTES,
    );
}
