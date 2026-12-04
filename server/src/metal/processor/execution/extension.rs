//! Resident native segment material and exclusive Unit lifetime claim.

use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::metal::processor::treaty::{ProcessorId, extension::NativeSegment};

/// One image-supplied, stable native segment and its complete save material.
/// The erased reference selects a Unit's original segment at an ordinary
/// boundary, not the native register backend or a global resource pool.
pub struct Supply {
    segment: UnsafeCell<&'static mut dyn NativeSegment>,
    claimed: AtomicBool,
    recovery: Option<(usize, usize)>,
    processor: ProcessorId,
    peer: Option<ProcessorId>,
}

// The unique claim spans construction, every occupancy, and retirement.
// No other access is exposed while claimed; claims synchronize reuse.
unsafe impl Sync for Supply {}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ClaimError {
    Busy,
    Processor,
}

impl Supply {
    // The RV64 segment is the current producer of resident image supplies.
    #[cfg(all(limen_target, target_arch = "riscv64"))]
    pub(in crate::metal::processor) const fn from_segment(
        segment: &'static mut dyn NativeSegment,
        recovery: Option<(usize, usize)>,
        processor: ProcessorId,
        peer: Option<ProcessorId>,
    ) -> Self {
        Self {
            segment: UnsafeCell::new(segment),
            claimed: AtomicBool::new(false),
            recovery,
            processor,
            peer,
        }
    }

    pub(crate) const fn recovery(&self) -> Option<(usize, usize)> {
        self.recovery
    }

    pub(crate) fn affinity(&self) -> Option<ProcessorId> {
        self.peer.is_none().then_some(self.processor)
    }

    pub(crate) fn processors(&self) -> (ProcessorId, Option<ProcessorId>) {
        (self.processor, self.peer)
    }

    pub(crate) fn permits(&self, processor: ProcessorId) -> bool {
        self.processor == processor || self.peer == Some(processor)
    }

    pub(crate) fn claim(&'static self, processor: ProcessorId) -> Result<Lease, ClaimError> {
        self.claimed
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| ClaimError::Busy)?;
        let segment = unsafe { &mut **self.segment.get() };
        if !self.permits(processor) {
            self.claimed.store(false, Ordering::Release);
            return Err(ClaimError::Processor);
        }
        // Initialize before publication, outside Unit/Room protection.
        segment.reset();
        Ok(Lease { supply: self })
    }

    /// # Safety
    /// The original Unit owns the live lease, is actually Running, and
    /// owns the sole mutable use through all pauses. Retirement cannot
    /// run until this use has ended or its stack is no longer accessible.
    pub(crate) unsafe fn run(&self, pause: &mut dyn FnMut()) -> Option<usize> {
        assert!(self.claimed.load(Ordering::Relaxed));
        unsafe { (&mut **self.segment.get()).run(pause) }
    }
}

/// The original Unit's exclusive claim. Drop is reached only on rejected
/// construction or after its actual Room admission/continuation retires.
pub(crate) struct Lease {
    supply: &'static Supply,
}

impl Lease {
    pub(crate) fn supply(&self) -> &'static Supply {
        self.supply
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.supply.claimed.store(false, Ordering::Release);
    }
}
