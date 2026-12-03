//! Joint projection into an existing address relation.
use super::super::{ContextId, Error, State};
use super::{MappingId, ProjectionId};
use super::{MappingObservation, Phase, Placement};
use crate::basis::{nest::ContextPermit, pend::HoldingAccess};

/// The trusted address owner selects both endpoints. The receiving processor
/// must still join the original Context branch and Cell in the publication.
#[derive(Clone, Copy)]
pub struct ProjectRequest {
    pub(crate) mapping: MappingId,
    pub(crate) context: ContextId,
    pub(crate) rights: crate::basis::cell::Rights,
    pub(crate) permit: HoldingAccess<ContextPermit>,
}

impl ProjectRequest {
    pub fn context(self) -> ContextId {
        self.context
    }
}

pub(crate) type ProjectPosition = (
    MappingObservation,
    ProjectionId,
    Option<crate::basis::pend::Registration>,
);

impl State {
    pub(crate) fn remove_projection(&mut self, id: ProjectionId) -> Result<(), Error> {
        self.refresh_view(id)?.remove();
        Ok(())
    }

    pub(crate) fn project_position(
        &mut self,
        request: ProjectRequest,
    ) -> Result<ProjectPosition, Error> {
        let context = request.context;
        if self.record(context.nest())?.phase != Phase::Open
            || self.context_phase(context)? != Phase::Open
        {
            return Err(Error::Shut);
        }
        let mapping = self.mappings.original(request.mapping)?;
        let relation = mapping.relation();
        if !mapping.admits_project() {
            return Err(Error::Shut);
        }
        if self.at_endpoints(request.mapping, context)?.is_some() {
            return Err(Error::Conflict);
        }
        self.allows_new_effect(relation.range)?;
        relation
            .placement
            .check(self, context.nest(), relation.range)?;
        let span = match relation.placement {
            Placement::Reserved(id) => self.spans.authorization(id)?,
            Placement::Standalone => None,
        };
        let id = ProjectionId {
            mapping: request.mapping,
            context,
            position: self.projection_index.prepare()?,
        };
        Ok((relation, id, span))
    }
}

impl super::Nest {
    pub fn prepare_project(
        &self,
        mapping: MappingId,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        rights: crate::basis::cell::Rights,
    ) -> Result<ProjectRequest, Error> {
        if mapping.nest() != context.nest() {
            return Err(Error::Scope);
        }
        let request = ProjectRequest {
            mapping,
            context,
            rights,
            permit,
        };
        self.state.acquire(|state| {
            state.project_position(request)?;
            Ok(request)
        })?
    }
}
