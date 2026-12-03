//! The original native read operation and its local execution eligibility.

use core::{marker::PhantomData, num::NonZeroU64};

#[cfg(limen_target)]
use crate::metal::memory::access::treaty::register::RegisterWindow;
use crate::metal::processor::treaty::ProcessorId;

#[cfg(any(limen_target, test))]
use super::treaty::counter::Register;

pub(super) mod rate;

#[cfg_attr(
    not(any(limen_target, test)),
    expect(
        dead_code,
        reason = "only native or controlled observations admit a counter"
    )
)]
pub(super) struct Counter {
    processor: ProcessorId,
    frequency: NonZeroU64,
    read: Read,
    same_processor: PhantomData<*mut ()>,
}

#[cfg_attr(
    not(any(limen_target, test)),
    expect(dead_code, reason = "only native or controlled counter observations")
)]
enum Read {
    Register(unsafe fn() -> u64),
    #[cfg(limen_target)]
    Mapped {
        window: RegisterWindow<'static>,
        observe: fn(&RegisterWindow<'_>) -> Option<u64>,
    },
}

#[cfg_attr(
    not(any(limen_target, test)),
    expect(
        dead_code,
        reason = "only native or controlled observations admit and read a counter"
    )
)]
impl Counter {
    /// Bind the actual native register operation after its source admission.
    /// The source description need not be retained by the read operation.
    ///
    /// # Safety
    /// The caller verifies the executing processor and every condition of
    /// Register for the entire lifetime of the resulting counter.
    #[cfg(any(limen_target, test))]
    pub(super) unsafe fn register<R: Register>(
        processor: ProcessorId,
        description: &R::Description<'_>,
    ) -> Result<Self, R::Failure> {
        let frequency = unsafe { R::frequency(description) }?;
        Ok(Self {
            processor,
            frequency,
            read: Read::Register(R::read),
            same_processor: PhantomData,
        })
    }

    #[cfg(limen_target)]
    pub(super) fn mapped(
        processor: ProcessorId,
        frequency: NonZeroU64,
        window: RegisterWindow<'static>,
        observe: fn(&RegisterWindow<'_>) -> Option<u64>,
    ) -> Self {
        Self {
            processor,
            frequency,
            read: Read::Mapped { window, observe },
            same_processor: PhantomData,
        }
    }

    pub(super) const fn processor(&self) -> ProcessorId {
        self.processor
    }

    pub(super) const fn frequency(&self) -> NonZeroU64 {
        self.frequency
    }

    pub(super) fn observe(&self, current: ProcessorId) -> Option<u64> {
        if self.processor != current {
            return None;
        }
        match &self.read {
            // The admitted source keeps the original native read valid.
            Read::Register(read) => Some(unsafe { read() }),
            #[cfg(limen_target)]
            Read::Mapped { window, observe } => observe(window),
        }
    }
}
