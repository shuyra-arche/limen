//! Original Current decision and independent historical result.
use super::{FlatId, HeldAt, Publication};
use crate::{
    basis::cell::{CareId, UseId},
    utils::identity::treaty::Key,
};
use core::num::NonZeroU64;

pub type Version = NonZeroU64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DecisionId(pub(super) Key<FlatId>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Boundary {
    pub held: HeldAt,
    pub maintenance: CareId,
    pub after: Option<UseId>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Preserve(Version),
    Restore(Version),
    Resume(Version),
    Discard,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Spec {
    pub boundary: Boundary,
    pub action: Action,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecisionState {
    Prepared,
    Cancelled,
    Preserved(Version),
    Restored(Publication),
    Resumed(Publication),
    Discarded,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Decision {
    pub id: DecisionId,
    pub spec: Spec,
    pub state: DecisionState,
}
