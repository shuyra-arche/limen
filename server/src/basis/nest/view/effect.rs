//! Position of the real effect in the owning provider, not native completion.
use super::ViewId;
use crate::basis::nest::CustodyPosition;
use crate::metal::identity::treaty::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectPosition {
    pub(crate) custody: CustodyPosition,
    pub(crate) local: Option<Slot>,
    pub(crate) projection: ViewId,
}
