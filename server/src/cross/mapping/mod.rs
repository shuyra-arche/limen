//! Joint admission of a Flat Resident page, an original Cell access and a Nest address.

mod adoption;
mod context;
mod processor;
pub use processor::{CpuContextSlot, CpuProgress};
mod device;
mod fixed;
pub use context::RootObservation;
mod internal;
pub use internal::ReserveIssuer;

use crate::{
    basis::{
        cell::{AccessId, AccessPreparation, CellRegion},
        flat::ResidentPage,
        nest::{CpuWorker, Error, MappingSource, Placement, ProjectionId, SpanId},
        pend::MAX_DEPTH,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};
use limen_treaty::model::{InternalAddress, NestRange};

impl MappingSource for ResidentPage<'_> {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan(plan).map_err(Error::Flat)
    }

    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: NestRange,
        target: NestRange,
        region: CellRegion,
    ) -> Result<(), Error> {
        if self.granule().get() != crate::metal::memory::mmu::internal::PAGE_BYTES {
            return Err(Error::Scope);
        }
        let selected = crate::basis::nest::relative_source_range(span, target, self.granule())?;
        self.validate(held, span.length(), selected, region)
            .map_err(Error::Flat)
    }
}

impl CpuWorker<'_, '_> {
    /// Map one original Resident source page into an ordinary reserved CPU span.
    /// Both original roles, the publication and the Cell are checked in the
    /// same Turn that accepts the access. This is a one-shot source selection.
    ///
    /// # Safety
    /// The local native mapping requirements of [Self::map] apply.
    pub unsafe fn map_resident(
        &mut self,
        span: SpanId,
        address: InternalAddress,
        receiver: &'static AccessPreparation,
        access: AccessId,
        page: &ResidentPage<'_>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        unsafe {
            self.map_checked::<{ 8 + MAX_DEPTH }>(
                Placement::Reserved(span),
                address,
                receiver,
                access,
                Some(page),
                mode,
            )
        }
    }
}
