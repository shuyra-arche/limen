use self::usage::OrdinaryAccesses;
use super::{Error, Generation, Plot, RetainedRange};

pub(super) struct GeneralStorage {
    pub(super) record: Option<GeneralRecord>,
    pub(super) accesses: OrdinaryAccesses,
}

pub(super) struct GeneralRecord {
    pub(super) allocation: Plot,
    pub(super) storage: Material,
    pub(super) admission: Admission,
    pub(super) last_maintenance: Option<Generation>,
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
    /// The Cell retains only its physical disposition. All byte accesses
    /// require an independently registered Context mapping.
    Unmapped,
    WithCareReceiver,
}

mod construction;
pub(in crate::basis) use construction::InitializedCell;
pub(super) use construction::OrdinaryPublication;
pub(in crate::basis) mod care;
pub(in crate::basis) mod conversion;
pub mod direct;
mod disposition;
pub use disposition::CellReturn;
mod publication;
pub(in crate::basis) use publication::IssueSeal;
pub use publication::{CellObject, CellPublicationId, PreparedCell, PrivateCell};
pub(super) mod usage;
