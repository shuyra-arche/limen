//! Claim and complete one physical effect for the original accepted work.
use super::{CareOutcome, Operation, Receipt, Use};
use core::sync::atomic::{
    AtomicU8,
    Ordering::{Acquire, Release},
};
use {
    crate::{
        basis::{
            cell::{self, grip},
            flat::Error,
        },
        utils::sync::treaty::TurnAcquireError,
    },
    metal::memory::access::treaty::ram::RetainedBytes,
};
pub(super) const READY: u8 = 0;
const EXECUTING: u8 = 1;
pub(super) const COMPLETED: u8 = 2;

/// The single executor owns these exact byte spans until it consumes them.
/// Dropping the claim does not certify a byte effect or return material.
#[must_use]
pub(in crate::basis::flat::care) struct EffectClaim<const N: usize> {
    spans: [RetainedBytes; N],
    effect: &'static AtomicU8,
}

impl EffectClaim<1> {
    /// The original coherent mapping must remain exclusive for the write.
    pub(in crate::basis::flat::care) unsafe fn clear(self) {
        let Self {
            spans: [bytes],
            effect,
        } = self;
        unsafe { bytes.clear() };
        effect.store(COMPLETED, Release);
    }
}

impl EffectClaim<2> {
    /// Both original coherent mappings must remain exclusive and disjoint.
    pub(in crate::basis::flat::care) unsafe fn copy(self) {
        let Self {
            spans: [source, destination],
            effect,
        } = self;
        unsafe { source.copy_to(destination) };
        effect.store(COMPLETED, Release);
    }
}

impl<const N: usize> Operation<N> {
    pub(in crate::basis::flat::care) fn claim(
        &'static self,
        ids: [grip::Id; N],
    ) -> Result<Option<EffectClaim<N>>, Error> {
        self.position.acquire(|position| {
            if let Some(receipt) = Receipt::read(position, ids) {
                return match receipt.state {
                    CareOutcome::Completed => Ok(None),
                    CareOutcome::Cancelled => Err(Error::Conflict),
                };
            }
            let active = position.pending().ok_or(Error::Gone)?;
            if active.ids() != ids {
                return Err(Error::Scope);
            }
            let Use::Ready(uses) = &active.state else {
                return Err(Error::Conflict);
            };
            let mut spans = [const { None }; N];
            for (span, access) in spans.iter_mut().zip(uses) {
                *span = Some(access.bytes().ok_or(cell::Error::Scope)?);
            }
            match self
                .effect
                .compare_exchange(READY, EXECUTING, Acquire, Acquire)
            {
                Ok(_) => Ok(Some(EffectClaim {
                    spans: spans.map(|span| span.expect("checked retained span")),
                    effect: &self.effect,
                })),
                Err(COMPLETED) => Ok(None),
                Err(EXECUTING) => Err(TurnAcquireError::Busy.into()),
                Err(_) => unreachable!("original effect state"),
            }
        })?
    }
}
