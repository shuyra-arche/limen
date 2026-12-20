use super::{Error, Generation, Plot, RetainedRange, grip};
use crate::utils::identity::treaty::LocalPosition;

mod admission;
use admission::Admission;
pub(in crate::basis) use admission::Exit as CareExit;

/// Ordinary registrations and the independently funded exception share
/// protection and a Cell identity. Neither uses capacity from the other.
pub(super) struct GeneralStorage {
    pub(super) record: Option<GeneralRecord>,
    pub(super) grips: grip::Book,
    exception: care::usage::Exception,
}

pub(super) struct GeneralRecord {
    pub(super) plot: Plot,
    pub(super) storage: Material,
    pub(super) admission: Admission<care::Care>,
}

impl GeneralStorage {
    pub(super) fn new<const N: usize>(storage: &'static mut grip::Pool<N>) -> Result<Self, Error> {
        // The exception follows the ordinary positions in the access key namespace.
        crate::utils::identity::treaty::Slot::new(N).ok_or(Error::Capacity)?;
        let grips = grip::Book::new(storage)?;
        Ok(Self {
            record: None,
            grips,
            exception: LocalPosition {
                generation: None,
                audience: (),
                state: None,
            },
        })
    }

    fn drained(&self) -> bool {
        self.grips.is_empty() && self.exception.state.is_none()
    }

    pub(super) fn record(&self) -> Result<&GeneralRecord, Error> {
        self.record.as_ref().ok_or(Error::Scope)
    }

    pub(super) fn record_mut(&mut self) -> Result<&mut GeneralRecord, Error> {
        self.record.as_mut().ok_or(Error::Scope)
    }
}

pub(super) enum Material {
    Retained(RetainedRange<'static>),
    /// The Cell retains only its physical disposition. All byte uses
    /// require an independently registered View in the Deck.
    Unmapped,
    WithCareReceiver,
}

mod construction;
pub(super) use construction::GeneralPublication;
pub(in crate::basis) use construction::InitializedCell;
pub(in crate::basis) mod care;
pub(in crate::basis) mod conversion;
pub mod direct;
mod disposition;
pub use disposition::CellReturn;
mod publication;
pub(in crate::basis) use publication::IssueSeal;
pub use publication::{CellObject, CellPublicationId, PreparedCell, PrivateCell};
mod snapshot;
