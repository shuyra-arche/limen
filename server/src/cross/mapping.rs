//! Joint admission of a Flat Resident page, an original Cell access and a Nest address.

use crate::{
    basis::{
        cell::{AccessId, AccessPreparation, CellRegion},
        flat::ResidentPage,
        nest::{Error, LocalNest, MappingSource, Placement, ProjectionId, SpanId},
        pend::MAX_DEPTH,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan},
};
use limen_treaty::model::{InternalAddress, InternalRange};

impl MappingSource for ResidentPage<'_> {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan(plan).map_err(Error::Flat)
    }

    fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        span: InternalRange,
        target: InternalRange,
        region: CellRegion,
    ) -> Result<(), Error> {
        self.validate(held, span, target, region)
            .map_err(Error::Flat)
    }
}

impl LocalNest<'_, '_> {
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
            self.map_checked::<{ 7 + MAX_DEPTH }>(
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
