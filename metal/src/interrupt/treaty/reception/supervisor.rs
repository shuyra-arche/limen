//! RISC-V supervisor local reception lines, independent of their producers.

use core::marker::PhantomData;

#[doc(hidden)]
pub use crate::interrupt::treaty::reception::registers::SupervisorOperations;

/// Select the native supervisor interrupt registers for the linked Image.
#[macro_export]
macro_rules! limen_supervisor_interrupts {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_SUPERVISOR_INTERRUPTS:
            $crate::interrupt::treaty::reception::supervisor::SupervisorOperations =
            $crate::interrupt::treaty::reception::supervisor::SupervisorOperations::new::<
                $registers,
            >();
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    Software,
    Timer,
    External,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Context,
    Busy,
}

/// Native operations belonging to the original supervisor reception source.
struct Operations {
    mask: fn(Cause) -> usize,
    valid: fn(u64) -> bool,
    enabled: fn() -> usize,
    set: fn(usize, bool),
}

/// Exclusive control of one supervisor reception line of the admitted Hart.
/// Does not install a Trap entry, grant global interrupt enable, or retire a
/// controller. The producer borrows this line for its whole active lifetime.
#[must_use]
pub struct Reception {
    hart: u64,
    cause: Cause,
    operations: &'static Operations,
    local: PhantomData<*mut ()>,
}

impl Reception {
    pub fn hart(&self) -> u64 {
        self.hart
    }

    pub fn cause(&self) -> Cause {
        self.cause
    }

    pub fn valid(&self) -> bool {
        (self.operations.valid)(self.hart)
    }

    pub fn enabled(&self) -> bool {
        (self.operations.enabled)() & (self.operations.mask)(self.cause) != 0
    }

    /// # Safety
    /// Hold the original line on its current hart, with the matching
    /// producer and entry ready before enabling delivery.
    pub unsafe fn set(&mut self, enabled: bool) {
        (self.operations.set)((self.operations.mask)(self.cause), enabled);
    }
}

/// The two independently borrowable reception lines of the original local CPU.
/// Their ownership is not duplicated by controller admission.
#[must_use]
pub struct Supervisor {
    pub timer: Reception,
    pub external: Reception,
}

#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
mod native {
    unsafe extern "Rust" {
        safe static LIMEN_SUPERVISOR_INTERRUPTS: SupervisorOperations;
    }

    use super::{Cause, Error, Operations, Reception, Supervisor, SupervisorOperations};
    use crate::processor::{
        executor::backend::{current_delivery, entry::status},
        treaty::try_current_processor,
    };
    use core::{cell::Cell, marker::PhantomData};

    /// One prepaid interrupt-owned delivery record in the native local storage.
    pub(crate) struct Delivery {
        claimed: Cell<bool>,
    }

    impl Delivery {
        pub(crate) const fn new() -> Self {
            Self {
                claimed: Cell::new(false),
            }
        }
    }

    fn valid(hart: u64) -> bool {
        try_current_processor().is_some_and(|current| current.get() as u64 == hart)
            && status().masked()
    }

    pub(super) fn enabled() -> usize {
        unsafe { (LIMEN_SUPERVISOR_INTERRUPTS.enabled)() }
    }

    fn set(mask: usize, enabled: bool) {
        unsafe { (LIMEN_SUPERVISOR_INTERRUPTS.set_enabled)(mask, enabled) };
    }

    static OPERATIONS: Operations = Operations {
        mask: |cause| (LIMEN_SUPERVISOR_INTERRUPTS.mask)(cause),
        valid,
        enabled,
        set,
    };

    impl Reception {
        fn new(hart: u64, cause: Cause) -> Self {
            Self {
                hart,
                cause,
                operations: &OPERATIONS,
                local: PhantomData,
            }
        }

        pub(crate) unsafe fn admit_software(hart: u64) -> Result<Self, Error> {
            let software = Self::new(hart, Cause::Software);
            if !software.valid() || software.enabled() || software.pending() {
                return Err(Error::Context);
            }
            Ok(software)
        }

        pub(crate) fn clear_software(&mut self) {
            unsafe { (LIMEN_SUPERVISOR_INTERRUPTS.clear_software)() };
        }

        pub fn pending(&self) -> bool {
            super::observed_pending(self.cause)
        }
    }

    impl Supervisor {
        /// Take the original local timer and external reception lines once.
        /// Major and Minor use the same installed Executor qualification.
        /// A failed check does not consume it; dropping a delivered line
        /// does not permit a second delivery or prove hardware retirement.
        pub fn take() -> Result<Self, Error> {
            let (processor, delivery) = current_delivery().ok_or(Error::Context)?;
            let hart = processor.get() as u64;
            let timer = Reception::new(hart, Cause::Timer);
            let external = Reception::new(hart, Cause::External);
            if !timer.valid() || timer.enabled() || external.enabled() {
                return Err(Error::Context);
            }
            if delivery.claimed.replace(true) {
                return Err(Error::Busy);
            }
            Ok(Self { timer, external })
        }
    }

    /// Observe the actual full supervisor enable register; no control is granted.
    pub(crate) fn all_masked() -> bool {
        enabled() == 0
    }

    pub(crate) fn decode(raw: usize) -> Option<Cause> {
        (LIMEN_SUPERVISOR_INTERRUPTS.decode)(raw)
    }

    pub(crate) fn observed_pending(cause: Cause) -> bool {
        let pending = unsafe { (LIMEN_SUPERVISOR_INTERRUPTS.pending)() };
        pending & (LIMEN_SUPERVISOR_INTERRUPTS.mask)(cause) != 0
    }

    pub(crate) fn enabled_covered(software: bool, timer: bool, external: bool) -> bool {
        let mut covered = 0;
        if software {
            covered |= (LIMEN_SUPERVISOR_INTERRUPTS.mask)(Cause::Software);
        }
        if timer {
            covered |= (LIMEN_SUPERVISOR_INTERRUPTS.mask)(Cause::Timer);
        }
        if external {
            covered |= (LIMEN_SUPERVISOR_INTERRUPTS.mask)(Cause::External);
        }
        enabled() & !covered == 0
    }
}

#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(crate) use native::{Delivery, all_masked, decode, enabled_covered, observed_pending};
