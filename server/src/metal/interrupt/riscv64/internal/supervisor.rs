//! RISC-V supervisor local reception lines, independent of their producers.

use core::marker::PhantomData;

#[cfg(all(limen_target, target_arch = "riscv64"))]
#[doc(hidden)]
pub use metal::interrupt::riscv::SupervisorOperations;

#[cfg(all(limen_target, target_arch = "riscv64"))]
unsafe extern "Rust" {
    pub(super) safe static LIMEN_SUPERVISOR_INTERRUPTS: SupervisorOperations;
}

/// Select the native supervisor interrupt registers for the linked Image.
#[cfg(all(limen_target, target_arch = "riscv64"))]
#[macro_export]
macro_rules! limen_supervisor_interrupts {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_SUPERVISOR_INTERRUPTS:
            $crate::metal::interrupt::riscv64::internal::supervisor::SupervisorOperations =
            $crate::metal::interrupt::riscv64::internal::supervisor::SupervisorOperations::new::<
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

impl Cause {
    fn mask(self) -> usize {
        match self {
            Self::Software => 1 << 1,
            Self::Timer => 1 << 5,
            Self::External => 1 << 9,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Context,
    Busy,
}

/// Native operations belonging to the original supervisor reception source.
struct Operations {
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

    pub(crate) fn valid(&self) -> bool {
        (self.operations.valid)(self.hart)
    }

    pub(crate) fn enabled(&self) -> bool {
        (self.operations.enabled)() & self.cause.mask() != 0
    }

    pub(crate) fn set(&mut self, enabled: bool) {
        (self.operations.set)(self.cause.mask(), enabled);
    }
}

/// The two independently borrowable reception lines of the original local CPU.
/// Their ownership is not duplicated by controller admission.
#[must_use]
pub struct Supervisor {
    pub timer: Reception,
    pub external: Reception,
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
mod native {
    use super::{Cause, Error, LIMEN_SUPERVISOR_INTERRUPTS, Operations, Reception, Supervisor};
    use crate::metal::processor::{
        executor::riscv64::{current_delivery, entry::status},
        treaty::try_current_processor,
    };
    use core::{cell::Cell, marker::PhantomData};

    /// One prepaid interrupt-owned delivery record in the native local storage.
    pub(in crate::metal) struct Delivery {
        claimed: Cell<bool>,
    }

    impl Delivery {
        pub(in crate::metal) const fn new() -> Self {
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

        #[cfg(limen_firmware = "sbi")]
        pub(crate) unsafe fn admit_software(hart: u64) -> Result<Self, Error> {
            let software = Self::new(hart, Cause::Software);
            if !software.valid() || software.enabled() || software.pending() {
                return Err(Error::Context);
            }
            Ok(software)
        }

        #[cfg(limen_firmware = "sbi")]
        pub(crate) fn clear_software(&mut self) {
            unsafe { (LIMEN_SUPERVISOR_INTERRUPTS.clear_software)() };
        }

        pub(crate) fn pending(&self) -> bool {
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
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) use native::Delivery;

/// Observe the actual full supervisor enable register; no control is granted.
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) fn all_masked() -> bool {
    native::enabled() == 0
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) fn observed_pending(cause: Cause) -> bool {
    let pending = unsafe { (LIMEN_SUPERVISOR_INTERRUPTS.pending)() };
    pending & cause.mask() != 0
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) fn enabled_covered(software: bool, timer: bool, external: bool) -> bool {
    let mut covered = 0;
    if software {
        covered |= Cause::Software.mask();
    }
    if timer {
        covered |= Cause::Timer.mask();
    }
    if external {
        covered |= Cause::External.mask();
    }
    native::enabled() & !covered == 0
}
