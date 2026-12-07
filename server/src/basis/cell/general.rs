use super::{Error, Generation, OrdinaryAccesses, Plot, RetainedRange, care};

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
    WithCareReceiver,
}
