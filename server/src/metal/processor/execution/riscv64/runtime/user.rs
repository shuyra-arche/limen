//! Fixed-local integer User entry and native capture back to its supervisor.

use core::{
    arch::{asm, naked_asm},
    marker::PhantomData,
    mem::offset_of,
    ops::Range,
    ptr,
};

use crate::metal::{
    chrono::treaty::Deadline,
    interrupt::{
        riscv64::internal::{
            supervisor,
            timer::{Failure as TimerFailure, Timer},
        },
        treaty::{AbsoluteTimer, StopTimer},
    },
    memory::mmu::internal::riscv64::{context::Context, format::Format},
    processor::{
        description::riscv64::status::{SUPERVISOR_PREVIOUS, Status},
        execution::runtime::RuntimeTrap,
        executor::{
            local,
            riscv64::{entry as machine, local as native},
        },
        treaty::{self, PageFaultOrigin, PageFaultReport, ProcessorId},
    },
};

use super::super::{
    continuation::{Frame, resume_frame},
    profile,
};

const USER_ECALL: usize = 8;
const TIMER_CAUSE: usize = (1 << (usize::BITS - 1)) | 5;
const INTERRUPTS_PREVIOUS: usize = 1 << 5;
const SUPERVISOR_USER_MEMORY: usize = 1 << 18;
const USER_END: usize = 1 << 38;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserError {
    Context,
    Root,
    Position,
    Cause,
    Busy,
}

/// Native first entry. The argument pair becomes a0/a1, not a call ABI.
pub struct UserStart {
    pub entry: usize,
    pub stack: usize,
    pub arguments: [usize; 2],
}

/// Executable and stack ranges in the exact retained Sv39 root.
pub struct UserMemory {
    pub root: Context,
    pub executable: Range<usize>,
    pub stack: Range<usize>,
}

/// One fixed-local native continuation, consumed for each actual entry.
/// Its owner retains the original execution and translation qualification.
pub struct UserContinuation {
    origin: &'static RuntimeTrap,
    processor: ProcessorId,
    memory: UserMemory,
    frame: Frame,
    local: PhantomData<*mut ()>,
}

/// The trusted observations of one real User-origin trap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UserReport {
    pub cause: usize,
    pub address: usize,
    pub pc: usize,
    pub stack: usize,
    pub tp: usize,
    pub gp: usize,
    pub arguments: [usize; 2],
}

/// A captured continuation still owned by its supervisor caller.
pub struct UserCapture {
    continuation: UserContinuation,
    cause: usize,
    address: usize,
}

/// Preparation or cleanup of an exclusive native Timer window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UserTimerError {
    Source,
    Native(UserError),
    Timer(TimerFailure),
}

impl From<UserError> for UserTimerError {
    fn from(error: UserError) -> Self {
        Self::Native(error)
    }
}
impl From<TimerFailure> for UserTimerError {
    fn from(error: TimerFailure) -> Self {
        Self::Timer(error)
    }
}

/// The original User frame and the exact still-owned comparator. No
/// continuation can be extracted until this physical comparison settles.
#[must_use]
pub struct UserTimedCapture<'timer, 'source> {
    pub(super) timer: &'timer mut Timer<'source>,
    pub(super) frame: TimedFrame,
}

// The native capture can be retained by the appointed owner without a
// self-reference to a comparator in the same resident record.
pub(super) struct TimedFrame {
    capture: UserCapture,
    comparison: u64,
    due: bool,
}

/// Only a genuine expired original comparison produces Timer.
pub enum UserTimedReturn {
    Timer(UserTimerCapture),
    Trap(UserCapture),
}

/// Actual User-origin timer capture after the original source is idle.
/// This can return to User but cannot request a Kernel dispatcher stop.
#[must_use]
pub struct UserTimerCapture {
    pub(super) capture: UserCapture,
    comparison: u64,
}

impl UserTimerCapture {
    pub fn report(&self) -> UserReport {
        self.capture.report()
    }
    pub fn comparison(&self) -> u64 {
        self.comparison
    }

    /// Argument registers, stack and original interrupted PC are unchanged.
    /// The caller still needs the actual current Unit and Room entry gate.
    pub fn resume(self) -> Result<UserContinuation, UserError> {
        self.capture.resume_interrupt()
    }
}

impl UserTimedCapture<'_, '_> {
    pub fn report(&self) -> UserReport {
        self.frame.capture.report()
    }

    /// Mask and drain only the original accepted comparison. A failure to
    /// confirm hardware returns the capture and retained driver to its owner.
    pub fn settle(self) -> Result<UserTimedReturn, (Self, UserTimerError)> {
        let Self { timer, frame } = self;
        frame
            .settle(timer)
            .map_err(|(frame, error)| (Self { timer, frame }, error))
    }
}

impl TimedFrame {
    pub(super) fn settle(
        mut self,
        timer: &mut Timer<'_>,
    ) -> Result<UserTimedReturn, (Self, UserTimerError)> {
        let interrupt = self.capture.cause == TIMER_CAUSE;
        let cleared = if interrupt {
            if !self.due {
                let valid = (|| {
                    let clock = timer.clock();
                    let observed = timer
                        .confirmed_deadline()?
                        .and_then(|deadline| clock.count_for(deadline));
                    Ok::<_, TimerFailure>(
                        observed == Some(self.comparison) && timer.pending()? && timer.due()?,
                    )
                })();
                match valid {
                    Ok(true) => self.due = true,
                    Ok(false) => return Err((self, UserTimerError::Source)),
                    Err(error) => return Err((self, error.into())),
                }
            }
            // The private capture proves the original U trap and the typed
            // exclusively borrowed timer retained an actual due comparison.
            unsafe { timer.stop_due() }
        } else {
            // This arm serves only this one window. An earlier synchronous
            // trap closes that arm without manufacturing an expiry receipt.
            unsafe { timer.clear() }
        };
        if let Err(error) = cleared {
            return Err((self, error.into()));
        }
        if interrupt {
            Ok(UserTimedReturn::Timer(UserTimerCapture {
                capture: self.capture,
                comparison: self.comparison,
            }))
        } else {
            Ok(UserTimedReturn::Trap(self.capture))
        }
    }
}

impl UserCapture {
    pub(crate) fn timer_interrupted(&self) -> bool {
        self.cause == TIMER_CAUSE
    }

    pub(crate) fn original_timer_pending(&self) -> bool {
        let pending: usize;
        unsafe { asm!("csrr {}, sip", out(reg) pending, options(nostack, nomem)) };
        self.timer_interrupted() && pending & (1 << 5) != 0
    }

    pub fn report(&self) -> UserReport {
        let frame = &self.continuation.frame;
        UserReport {
            cause: self.cause,
            address: self.address,
            pc: frame.pc,
            stack: frame.registers[2],
            tp: frame.registers[4],
            gp: frame.registers[3],
            arguments: [frame.registers[10], frame.registers[11]],
        }
    }

    pub(crate) fn resume_interrupt(self) -> Result<UserContinuation, UserError> {
        self.continuation.check_position()?;
        Ok(self.continuation)
    }

    /// Architectural facts from this exact User frame on its retained root.
    /// This report alone grants no right to reserve a fault or reenter.
    pub(crate) fn page_fault(&self) -> Option<PageFaultReport> {
        use limen_treaty::model::InternalAddress;

        Some(PageFaultReport {
            origin: PageFaultOrigin::User,
            processor: self.continuation.processor,
            pc: InternalAddress::new(self.continuation.frame.pc as u64),
            address: InternalAddress::new(self.address as u64),
            cause: super::fault::from_scause(self.cause)?,
            satp: self.continuation.memory.root.bits(),
        })
    }

    pub(crate) fn call(&self) -> Option<(u64, [u64; 6])> {
        (self.cause == USER_ECALL).then(|| {
            let registers = &self.continuation.frame.registers;
            (
                registers[17] as u64,
                core::array::from_fn(|index| registers[10 + index] as u64),
            )
        })
    }

    pub(crate) fn reply(self, words: [u64; 3]) -> Result<UserContinuation, UserError> {
        let mut next = self.after_call()?;
        for (register, value) in next.frame.registers[10..13].iter_mut().zip(words) {
            *register = value as usize;
        }
        Ok(next)
    }

    /// Keep the exact faulting instruction. Only the original admitted
    /// recovery path can use this continuation for another entry.
    pub(crate) fn retry(self) -> Result<UserContinuation, UserError> {
        self.page_fault().ok_or(UserError::Cause)?;
        self.continuation.check_position()?;
        Ok(self.continuation)
    }

    /// Select the next instruction after the original ECALL. No call
    /// is interpreted here and no grant to enter is conferred by this result.
    pub fn after_call(mut self) -> Result<UserContinuation, UserError> {
        if self.cause != USER_ECALL {
            return Err(UserError::Cause);
        }
        self.continuation.frame.pc = self
            .continuation
            .frame
            .pc
            .checked_add(4)
            .ok_or(UserError::Position)?;
        self.continuation.check_position()?;
        Ok(self.continuation)
    }
}

impl UserContinuation {
    fn check_position(&self) -> Result<(), UserError> {
        let sp = self.frame.registers[2];
        let pc = self.frame.pc;
        // A captured SP may name arbitrary data. Only a checked point in
        // the original stack (or its exclusive top) is eligible to reenter.
        if pc.is_multiple_of(2)
            && self.memory.executable.contains(&pc)
            && pc
                .checked_add(4)
                .is_some_and(|end| end <= self.memory.executable.end)
            && sp.is_multiple_of(16)
            && sp < USER_END
            && self.memory.stack.start < sp
            && sp <= self.memory.stack.end
        {
            Ok(())
        } else {
            Err(UserError::Position)
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct UserSource {
    software: bool,
    timer: bool,
    external: bool,
}

impl UserSource {
    pub(super) const MASKED: Self = Self {
        software: false,
        timer: false,
        external: false,
    };
    const TIMER: Self = Self {
        timer: true,
        ..Self::MASKED
    };
    pub(super) const SOFTWARE: Self = Self {
        software: true,
        ..Self::MASKED
    };
    pub(super) const EXTERNAL: Self = Self {
        external: true,
        ..Self::MASKED
    };
    #[cfg(limen_firmware = "sbi")]
    pub(super) const EXTERNAL_SOFTWARE: Self = Self {
        external: true,
        ..Self::SOFTWARE
    };
}

pub(super) struct Window {
    supervisor: Frame,
    capture: Option<(Frame, usize, usize)>,
    processor: ProcessorId,
    root: Context,
}

impl RuntimeTrap {
    pub(crate) fn supports_funded_user(&self) -> bool {
        self.material.sources.timer() && supervisor::enabled_covered(false, true, false)
    }

    /// The original Fund arming remains resident. No mutable borrowing of
    /// its comparator crosses the actual User instructions.
    pub(crate) unsafe fn capture_funded_user(
        &'static self,
        continuation: UserContinuation,
    ) -> Option<UserCapture> {
        if !self.supports_funded_user() {
            return None;
        }
        unsafe { self.capture_user(continuation, UserSource::TIMER) }.ok()
    }

    /// Prepare integer User entry on the exact installed runtime and root.
    ///
    /// # Safety
    /// The original translation owner supplies these User RX and RW/NX
    /// ranges, the start and argument pair. Their mapping and underlying
    /// objects remain held until the continuing owner settles execution.
    /// Supervisor image and both trusted stacks stay supervisor-only.
    pub unsafe fn prepare_user(
        &'static self,
        memory: UserMemory,
        start: UserStart,
    ) -> Result<UserContinuation, UserError> {
        self.prepare_user_in(memory, start, UserSource::MASKED)
    }

    pub(crate) unsafe fn prepare_funded_user(
        &'static self,
        memory: UserMemory,
        start: UserStart,
    ) -> Result<UserContinuation, UserError> {
        self.prepare_user_in(memory, start, UserSource::TIMER)
    }

    fn prepare_user_in(
        &'static self,
        memory: UserMemory,
        start: UserStart,
        source: UserSource,
    ) -> Result<UserContinuation, UserError> {
        let (processor, status) = self.user_context(memory.root, source)?;
        let low = |range: &Range<usize>| {
            0 < range.start && range.start < range.end && range.end <= USER_END
        };
        if !low(&memory.executable)
            || !low(&memory.stack)
            || (memory.executable.start < memory.stack.end
                && memory.stack.start < memory.executable.end)
        {
            return Err(UserError::Position);
        }
        let mut frame = empty_frame();
        frame.registers[2] = start.stack;
        frame.registers[10..12].copy_from_slice(&start.arguments);
        frame.pc = start.entry;
        frame.status = user_status(status.bits());
        let continuation = UserContinuation {
            origin: self,
            processor,
            memory,
            frame,
            local: PhantomData,
        };
        continuation.check_position()?;
        Ok(continuation)
    }

    /// Enter the original continuation and capture its next real User trap.
    ///
    /// # Safety
    /// The original frame and both held ranges remain valid while a
    /// possible rejection is checked. Before an entry can succeed, the
    /// caller must revalidate exact live execution authorization on this
    /// processor and retain the mappings for the entire step. No protected
    /// Turn or exclusive machine borrow may straddle User instructions.
    /// Capturing does not leave the occupancy.
    pub unsafe fn enter_user(
        &'static self,
        continuation: UserContinuation,
    ) -> Result<UserCapture, UserError> {
        unsafe { self.capture_user(continuation, UserSource::MASKED) }.map_err(|(_, error)| error)
    }

    /// Run one User window with an exclusively appointed local timer.
    ///
    /// # Safety
    /// The caller meets enter_user's exact authorization and mapping
    /// contract. This timer is available solely for the appointed window;
    /// no independent wake or stop obligation may rely on it.
    pub unsafe fn enter_user_until<'timer, 'source>(
        &'static self,
        continuation: UserContinuation,
        timer: &'timer mut Timer<'source>,
        deadline: Deadline<'_>,
    ) -> Result<UserTimedCapture<'timer, 'source>, UserTimerError> {
        unsafe { self.enter_user_timer(continuation, timer, deadline, UserSource::MASKED) }
            .map_err(|(_, error)| error)
    }

    // Appointed callers keep an unentered continuation on any refusal. The
    // original owner still holds a possibly uncertain comparator effect.
    pub(super) unsafe fn enter_user_timer<'timer, 'source>(
        &'static self,
        continuation: UserContinuation,
        timer: &'timer mut Timer<'source>,
        deadline: Deadline<'_>,
        admitted: UserSource,
    ) -> Result<UserTimedCapture<'timer, 'source>, (UserContinuation, UserTimerError)> {
        let (processor, _) = match self.user_context(continuation.memory.root, admitted) {
            Ok(context) => context,
            Err(error) => return Err((continuation, error.into())),
        };
        if !self.material.sources.timer()
            || !ptr::eq(self, continuation.origin)
            || processor != continuation.processor
            || timer.clock().processor() != processor.get()
        {
            return Err((continuation, UserTimerError::Source));
        }
        if let Err(error) = continuation.check_position() {
            return Err((continuation, error.into()));
        }
        let Some(comparison) = timer.clock().count_for(deadline) else {
            return Err((continuation, UserTimerError::Source));
        };
        if let Err(error) = timer.arm_at(deadline) {
            return Err((continuation, error.into()));
        }
        if timer.coverage().is_err() {
            let error = unsafe { timer.clear() }
                .err()
                .map_or(UserTimerError::Source, Into::into);
            return Err((continuation, error));
        }
        let sources = UserSource {
            timer: true,
            ..admitted
        };
        let capture = match unsafe { self.capture_user(continuation, sources) } {
            Ok(capture) => capture,
            Err((continuation, error)) => {
                let error = unsafe { timer.clear() }
                    .err()
                    .map_or(error.into(), Into::into);
                return Err((continuation, error));
            }
        };
        Ok(UserTimedCapture {
            timer,
            frame: TimedFrame {
                capture,
                comparison,
                due: false,
            },
        })
    }

    // No branch may permit unsupported sources into a User capture.
    pub(super) unsafe fn capture_user(
        &'static self,
        mut continuation: UserContinuation,
        source: UserSource,
    ) -> Result<UserCapture, (UserContinuation, UserError)> {
        let (processor, status) = match self.check_user(&continuation, source) {
            Ok(context) => context,
            Err(error) => return Err((continuation, error)),
        };
        let mut window = Window {
            supervisor: empty_frame(),
            capture: None,
            processor,
            root: continuation.memory.root,
        };
        let active = self.material.active_user();
        // The slot belongs exclusively to the admitted hart. Supervisor
        // admission and the actual interrupt masks precede publication.
        if !unsafe { active.read() }.is_null() {
            return Err((continuation, UserError::Busy));
        }
        continuation.frame.status = user_status(status.bits());
        unsafe {
            active.write(&raw mut window);
            enter(&raw const continuation.frame, &raw mut window.supervisor);
            active.write(ptr::null_mut());
        }
        let (frame, cause, address) = window.capture.expect("exact native User capture");
        continuation.frame = frame;
        Ok(UserCapture {
            continuation,
            cause,
            address,
        })
    }

    pub(super) fn check_user(
        &self,
        continuation: &UserContinuation,
        source: UserSource,
    ) -> Result<(ProcessorId, Status), UserError> {
        let (processor, status) = self.user_context(continuation.memory.root, source)?;
        if !ptr::eq(self, continuation.origin) || processor != continuation.processor {
            return Err(UserError::Context);
        }
        continuation.check_position()?;
        Ok((processor, status))
    }

    fn user_context(
        &self,
        root: Context,
        source: UserSource,
    ) -> Result<(ProcessorId, Status), UserError> {
        let owner = local::ordinary_local().ok_or(UserError::Context)?;
        let status = machine::status();
        if !owner.runtime().is_some_and(|active| ptr::eq(self, active))
            || !profile::integer(status)
            || !supervisor::enabled_covered(source.software, source.timer, source.external)
            || status.bits() & SUPERVISOR_USER_MEMORY != 0
            || !native::trap_storage_integer()
            || !treaty::can_switch()
        {
            return Err(UserError::Context);
        }
        if root.mode() != Some(Format::Sv39) || Context::current() != Some(root) {
            return Err(UserError::Root);
        }
        Ok((owner.identity(), status))
    }
}

fn empty_frame() -> Frame {
    Frame {
        registers: [0; 32],
        status: 0,
        pc: 0,
        extension: 0,
        reserved: 0,
    }
}

fn user_status(status: usize) -> usize {
    status & !(SUPERVISOR_PREVIOUS | INTERRUPTS_PREVIOUS | SUPERVISOR_USER_MEMORY)
}

/// Called only after the original vector restores trusted TP and GP.
pub(super) extern "C" fn capture(frame: &Frame, cause: usize) -> *const Frame {
    let status = Status::from_bits(frame.status);
    let Some((processor, runtime)) = local::interrupt_local() else {
        return ptr::null();
    };
    if status.previous_supervisor() || !profile::integer(status) {
        return ptr::null();
    }
    // Only that verified hart may read its armed caller window.
    let window = unsafe { runtime.material.active_user().read().as_mut() };
    let Some(window) = window else {
        return ptr::null();
    };
    if processor != window.processor
        || window.capture.is_some()
        || Context::current() != Some(window.root)
    {
        return ptr::null();
    }
    let address;
    unsafe { asm!("csrr {}, stval", out(reg) address, options(nomem, nostack)) };
    window.capture = Some((*frame, cause, address));
    &raw const window.supervisor
}

/// Save the actual supervisor ABI continuation on its own stack, then
/// restore the separately checked User frame. The captured User SP is never
/// the frame-restoration stack or a source of supervisor authority.
#[unsafe(naked)]
unsafe extern "C" fn enter(_user: *const Frame, _supervisor: *mut Frame) {
    naked_asm!(
        "sd ra, 1*8(a1)",
        "sd sp, 2*8(a1)",
        "sd gp, 3*8(a1)",
        "sd tp, 4*8(a1)",
        "sd s0, 8*8(a1)",
        "sd s1, 9*8(a1)",
        "sd s2, 18*8(a1)",
        "sd s3, 19*8(a1)",
        "sd s4, 20*8(a1)",
        "sd s5, 21*8(a1)",
        "sd s6, 22*8(a1)",
        "sd s7, 23*8(a1)",
        "sd s8, 24*8(a1)",
        "sd s9, 25*8(a1)",
        "sd s10, 26*8(a1)",
        "sd s11, 27*8(a1)",
        "sd ra, {pc}(a1)",
        "csrr t0, sstatus",
        "ori t0, t0, {supervisor}",
        "andi t0, t0, {interrupts_off}",
        "sd t0, {status}(a1)",
        "tail {resume}",
        pc = const offset_of!(Frame, pc),
        status = const offset_of!(Frame, status),
        supervisor = const SUPERVISOR_PREVIOUS,
        interrupts_off = const !(INTERRUPTS_PREVIOUS as isize),
        resume = sym resume_frame,
    )
}
