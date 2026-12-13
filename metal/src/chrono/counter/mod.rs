//! The original native read operation and its local execution eligibility.

use core::{marker::PhantomData, num::NonZeroU64};

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
use crate::memory::access::treaty::register::RegisterWindow;
use crate::processor::treaty::ProcessorId;

use super::treaty::counter::Register;

pub(super) mod rate;

pub(super) struct Counter {
    processor: ProcessorId,
    frequency: NonZeroU64,
    read: Read,
    same_processor: PhantomData<*mut ()>,
}

enum Read {
    Register(unsafe fn() -> u64),
    #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
    Mapped {
        window: RegisterWindow<'static>,
        observe: fn(&RegisterWindow<'_>) -> Option<u64>,
    },
}

impl Counter {
    /// Bind the actual native register operation after its source admission.
    /// The source description need not be retained by the read operation.
    ///
    /// # Safety
    /// The caller verifies the executing processor and every condition of
    /// Register for the entire lifetime of the resulting counter.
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

    #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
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
            #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
            Read::Mapped { window, observe } => observe(window),
        }
    }
}
