//! The common observation permitted by a verified native interrupt entry.

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use super::Irq;
use super::ProcessorId;
#[cfg(target_arch = "riscv64")]
use super::TimerInterrupt;

mod sealed {
    pub trait Sealed {}
}

/// The executing processor of the original live interrupt context.
///
/// Only a native entry can provide this context. Observing its processor
/// grants neither ordinary protection nor receipt, completion or stop rights.
pub(in crate::metal) trait InterruptContext: sealed::Sealed {
    fn processor(&self) -> ProcessorId;
}

#[cfg(target_arch = "riscv64")]
impl sealed::Sealed for TimerInterrupt<'_> {}

#[cfg(target_arch = "riscv64")]
impl InterruptContext for TimerInterrupt<'_> {
    fn processor(&self) -> ProcessorId {
        self.processor()
    }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl sealed::Sealed for Irq<'_> {}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
impl InterruptContext for Irq<'_> {
    fn processor(&self) -> ProcessorId {
        self.processor()
    }
}
