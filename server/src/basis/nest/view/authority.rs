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

/// Selection by the original address owner of one view and one revision.
/// The receiving provider validates the operation holding
/// together with the live view dependencies when admitting the change.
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

/// An independently checked original pier scope for native memo providers.
#[derive(Clone, Copy)]
pub(crate) struct PierAudience(cell::Audience);

impl PierAudience {
    pub(crate) fn into_audience(self) -> cell::Audience {
        self.0
    }

    pub(crate) fn qualified(deck: DeckId, scope: QualificationId) -> Self {
        Self(cell::Audience::qualified_sources(deck, scope))
    }

    pub(crate) fn slot(deck: DeckId, slot: PierId) -> Self {
        Self(cell::Audience::selected_source(deck, slot))
    }

    pub(crate) fn link(original: LinkId) -> Self {
        Self(cell::Audience::reserved_source(original))
    }
}

pub(crate) struct ViewEdit<'a> {
    pub(crate) stack_payload: bool,
    pub(super) memo: &'a mut Memo,
    pub(crate) placement: Placement,
    pub(crate) range: NestRange,
    pub(super) view: &'a mut View,
}

impl ViewEdit<'_> {
    pub(crate) fn view(&self) -> &View {
        self.view
    }

    /// The native owner has confirmed this exact effect under the joined
    /// view gates. Only the original Installing view can activate.
    pub(crate) fn activate(&mut self) {
        self.view.activate();
    }

    pub(super) fn memo_open(&self) -> bool {
        self.memo.admits_project()
    }

    pub(crate) fn remove(&mut self) {
        if self.view.stage.remove() {
            self.memo.views.begin_removal();
        }
    }
}
