use self::usage::GeneralUses;
use super::{Error, Plot, RetainedRange};
use crate::utils::identity::treaty::LocalPosition;

pub(super) struct GeneralStorage {
    pub(super) record: Option<GeneralRecord>,
    pub(super) uses: GeneralUses,
}

pub(super) struct GeneralRecord {
    pub(super) plot: Plot,
    pub(super) storage: Material,
    pub(super) admission: LocalPosition<Admission>,
}

impl GeneralStorage {
    pub(super) fn record(&self) -> Result<&GeneralRecord, Error> {
        self.record.as_ref().ok_or(Error::Scope)
    }

    pub(super) fn record_mut(&mut self) -> Result<&mut GeneralRecord, Error> {
        self.record.as_mut().ok_or(Error::Scope)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Admission {
    Open,
    Maintaining(care::Care),
    Shut,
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
pub(super) mod usage;
