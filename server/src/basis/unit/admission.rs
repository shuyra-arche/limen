//! First-admission restrictions belong to the exact living Unit. The
//! ordinary and delayed paths borrow the same original binding under Turn.
use super::{Error, KernelBinding, Records, State, UnitId};
use crate::basis::room::{AdmissionId, Class, Processors};
use core::{
    num::NonZeroU64,
    sync::atomic::{AtomicU64, Ordering},
};

/// A unique, prepaid result position passed to the founder by exclusive
/// reference. Closing the original Unit never turns this into a new grant.
pub struct FirstAdmission(AtomicU64);
impl FirstAdmission {
    pub const fn new() -> Self {
        Self(AtomicU64::new(0))
    }
    /// Diagnostic sequence of the committed admission. Never an authority.
    pub fn decision(&self) -> Option<NonZeroU64> {
        NonZeroU64::new(self.0.load(Ordering::Acquire))
    }
}

/// Cannot be copied, constructed from a UnitId, or outlive the Unit Turn.
pub(crate) struct Submission<'a> {
    unit: UnitId,
    processors: Processors,
    class: Class,
    original: &'a mut Option<&'static FirstAdmission>,
}

impl Submission<'_> {
    pub(in crate::basis) fn placement(&self) -> (UnitId, Processors, Class) {
        (self.unit, self.processors, self.class)
    }
    pub(in crate::basis) fn commit(self, admission: AdmissionId) {
        if let Some(first) = self.original.take() {
            first.0.store(admission.serial().get(), Ordering::Release);
        }
    }
}

impl<Entry: 'static, Native: 'static, Material: 'static, Supply>
    Records<KernelBinding<Entry, Native>, Material, Supply>
{
    pub(crate) fn submission(
        &mut self,
        unit: UnitId,
        first: Option<&FirstAdmission>,
    ) -> Result<Option<(Submission<'_>, &mut Entry)>, Error> {
        let State::Living(bound) = &mut self.record(unit)?.state else {
            return Err(Error::NotLive);
        };
        let binding = &mut bound.binding;
        match (binding.first, first) {
            (None, None) => {}
            (Some(original), Some(claim)) if core::ptr::eq(original, claim) => {}
            _ => return Ok(None),
        }
        use crate::basis::unit::Affinity;
        let processors = match (&binding.extension, binding.affinity) {
            (Some(lease), _) => {
                let (original, peer) = lease.supply().processors();
                Processors::Qualified(original, peer)
            }
            (None, Affinity::Fixed(original)) => Processors::Qualified(original, None),
            (None, Affinity::Any) => Processors::Any,
            #[cfg(limen_target)]
            (None, Affinity::Paired { original, peer }) => {
                Processors::Qualified(original, Some(peer))
            }
        };

        Ok(Some((
            Submission {
                unit,
                processors,
                class: binding.class,
                original: &mut binding.first,
            },
            &mut binding.entry,
        )))
    }
}
