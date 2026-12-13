//! Resident native segment material and exclusive Unit lifetime claim.

use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::processor::treaty::{ProcessorId, extension::NativeSegment};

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
pub enum ClaimError {
    Busy,
    Processor,
}

impl Supply {
    /// Bind an independently supplied group set before publishing a Unit.
    ///
    /// # Safety
    /// The processor set and recovery interval describe exactly this
    /// segment. Its material covers every reachable group on both CPUs and
    /// remains exclusive and initialized throughout all future leases.
    pub const unsafe fn from_segment(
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

    pub const fn recovery(&self) -> Option<(usize, usize)> {
        self.recovery
    }

    pub fn affinity(&self) -> Option<ProcessorId> {
        self.peer.is_none().then_some(self.processor)
    }

    pub fn processors(&self) -> (ProcessorId, Option<ProcessorId>) {
        (self.processor, self.peer)
    }

    pub fn permits(&self, processor: ProcessorId) -> bool {
        self.processor == processor || self.peer == Some(processor)
    }

    pub fn claim(&'static self, processor: ProcessorId) -> Result<Lease, ClaimError> {
        self.claimed
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| ClaimError::Busy)?;
        if !self.permits(processor) {
            self.claimed.store(false, Ordering::Release);
            return Err(ClaimError::Processor);
        }
        // Initialize before publication, outside Unit/Room protection.
        unsafe { (&mut **self.segment.get()).reset() };
        Ok(Lease { supply: self })
    }

    /// # Safety
    /// The original Unit owns the live lease, is actually Running, and
    /// owns the sole mutable use through all pauses. Retirement cannot
    /// run until this use has ended or its stack is no longer accessible.
    pub unsafe fn run(&self, pause: &mut dyn FnMut()) -> Option<usize> {
        assert!(self.claimed.load(Ordering::Relaxed));
        unsafe { (&mut **self.segment.get()).run(pause) }
    }
}

/// The original Unit's exclusive claim. Drop is reached only on rejected
/// construction or after its actual Room admission/continuation retires.
pub struct Lease {
    supply: &'static Supply,
}

impl Lease {
    pub fn supply(&self) -> &'static Supply {
        self.supply
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.supply.claimed.store(false, Ordering::Release);
    }
}
