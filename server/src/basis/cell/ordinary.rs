use super::{Allocation, Error, Generation, OrdinaryAccesses, RetainedRange, maintenance};

pub(super) struct OrdinarySlot {
    pub(super) record: Option<OrdinaryRecord>,
    pub(super) accesses: OrdinaryAccesses,
}

pub(super) struct OrdinaryRecord {
    pub(super) allocation: Allocation,
    pub(super) storage: OrdinaryMaterial,
    pub(super) admission: Admission,
    pub(super) last_maintenance: Option<Generation>,
}

impl OrdinarySlot {
    pub(super) fn record(&self) -> Result<&OrdinaryRecord, Error> {
        self.record.as_ref().ok_or(Error::Scope)
    }

    pub(super) fn record_mut(&mut self) -> Result<&mut OrdinaryRecord, Error> {
        self.record.as_mut().ok_or(Error::Scope)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Admission {
    Open,
    Maintaining(maintenance::Maintenance),
    Shut,
}

pub(super) enum OrdinaryMaterial {
    Retained(RetainedRange<'static>),
    WithMaintenanceReceiver,
}
