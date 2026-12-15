//! The delivery fixture uses a logical Unit without a KernelBinding.
use crate::basis::{room::{AdmissionId, Class, Error, Processors, RoomState},unit::UnitId};

impl RoomState {
    pub(crate) fn submit_description(
        &mut self,
        unit: UnitId,
        processors: Processors,
    ) -> Result<AdmissionId, Error> {
        self.submit(unit, processors, Class::Ordinary)
    }
}
