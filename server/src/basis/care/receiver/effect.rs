//! Claim and complete one physical effect for the original accepted work.
use super::{CareOutcome, Receiver};
use core::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use {
    crate::{
        basis::{hold::Error, material::grip},
        utils::sync::treaty::TurnAcquireError,
    },
    metal::memory::access::treaty::ram::RetainedBytes,
};
pub(super) const READY: u8 = 0;
const EXECUTING: u8 = 1;
pub(super) const COMPLETED: u8 = 2;

impl<const N: usize> Receiver<N> {
    // Every taker holds the position Turn. Only that Turn can initialize
    // READY or move away from it. The executor only writes COMPLETED.
    fn take_bytes(&'static self, ids: [grip::Id; N]) -> Result<Option<[RetainedBytes; N]>, Error> {
        self.position.acquire(|position| {
            if let Some(outcome) = position.result_for(ids) {
                return match outcome {
                    CareOutcome::Completed => Ok(None),
                    CareOutcome::Cancelled => Err(Error::Conflict),
                };
            }
            let (_, active) = position.pending().ok_or(Error::Gone)?;
            if active.ids() != ids {
                return Err(Error::Scope);
            }
            match self.effect.load(Acquire) {
                READY => {
                    let spans = active.bytes()?.ok_or(Error::Conflict)?;
                    self.effect.store(EXECUTING, Relaxed);
                    Ok(Some(spans))
                }
                COMPLETED => Ok(None),
                EXECUTING => Err(TurnAcquireError::Busy.into()),
                _ => unreachable!("original effect state"),
            }
        })?
    }
}

impl Receiver<1> {
    /// The caller preserves coherent exclusive write access.
    pub(in crate::basis::care) unsafe fn run_zero(
        &'static self,
        id: grip::Id,
    ) -> Result<(), Error> {
        if let Some([bytes]) = self.take_bytes([id])? {
            unsafe { bytes.clear() };
            self.effect.store(COMPLETED, Release);
        }
        Ok(())
    }
}

impl Receiver<2> {
    /// The caller preserves the two disjoint coherent mappings.
    pub(in crate::basis::care) unsafe fn run_copy(
        &'static self,
        ids: [grip::Id; 2],
        #[cfg(test)] mut inspect: impl FnMut(),
    ) -> Result<(), Error> {
        if let Some([source, destination]) = self.take_bytes(ids)? {
            #[cfg(test)]
            inspect();
            unsafe { source.copy_to(destination) };
            #[cfg(test)]
            inspect();
            self.effect.store(COMPLETED, Release);
        }
        Ok(())
    }
}
