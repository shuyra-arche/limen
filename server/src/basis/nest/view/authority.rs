//! Exact request scope and edit access to the original Memo and View.
use super::{View, ViewId};
use crate::basis::cell;
use crate::basis::cell::Rights;
use crate::basis::nest::memo::Memo;
use crate::basis::nest::{
    DeckId, DeckPermit, LinkId, PierId, Placement, ProtectCompletion, QualificationId,
};
use crate::basis::pend::HoldingAccess;
use limen_treaty::model::NestRange;

/// Selection by the original address owner of one projection and one revision.
/// The receiving provider validates the operation holding
/// together with the live projection dependencies when admitting the change.
#[derive(Clone, Copy)]
pub struct ProtectRequest {
    pub(crate) completion: Option<&'static ProtectCompletion>,
    pub(crate) id: ViewId,
    pub(crate) revision: u64,
    pub(crate) rights: Rights,
    pub(crate) permit: HoldingAccess<DeckPermit>,
}

impl ProtectRequest {
    pub fn with_completion(self, receiver: &'static ProtectCompletion) -> Self {
        Self {
            completion: Some(receiver),
            ..self
        }
    }

    pub fn context(self) -> DeckId {
        self.id.context()
    }
}

/// An independently checked original requester scope for native mapping providers.
#[derive(Clone, Copy)]
pub(crate) struct RequesterAudience(cell::Audience);

impl RequesterAudience {
    pub(crate) fn into_audience(self) -> cell::Audience {
        self.0
    }

    pub(crate) fn qualified(context: DeckId, scope: QualificationId) -> Self {
        Self(cell::Audience::qualified_sources(context, scope))
    }

    pub(crate) fn slot(context: DeckId, slot: PierId) -> Self {
        Self(cell::Audience::selected_source(context, slot))
    }

    pub(crate) fn association(original: LinkId) -> Self {
        Self(cell::Audience::reserved_source(original))
    }
}

pub(crate) struct ViewEdit<'a> {
    #[cfg(limen_target)]
    pub(crate) stack_payload: bool,
    pub(super) mapping: &'a mut Memo,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    pub(super) projection: &'a mut View,
}

impl ViewEdit<'_> {
    pub(crate) fn projection(&self) -> &View {
        self.projection
    }

    /// The native owner has confirmed this exact effect under the joined
    /// projection gates. Only the original Installing view can activate.
    pub(crate) fn activate(&mut self) {
        self.projection.activate();
    }

    pub(super) fn memo_open(&self) -> bool {
        self.mapping.admits_project()
    }

    pub(crate) fn remove(&mut self) {
        if self.projection.stage.remove() {
            self.mapping.views.begin_removal();
        }
    }
}
