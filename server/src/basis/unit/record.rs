//! Resident Unit records and their original material, independent of its machine representation.

use core::num::NonZeroU64;

use super::{Origin, State, continuation::Execution, inspection::Inspection, supervision::Members};

/// Actual resident Unit record storage, supplied independently of stacks.
pub struct Record<Binding, Material> {
    pub(super) generation: Option<NonZeroU64>,
    pub(super) state: State<Execution<Binding, Material>>,
    pub(super) origin: Origin,
    pub(super) hosted: bool,
    pub(super) members: Members,
    pub(super) inspection: Inspection,
}

impl<Binding, Material> Record<Binding, Material> {
    pub const EMPTY: Self = Self {
        generation: None,
        state: State::Vacant(None),
        origin: Origin {
            creator: None,
            supervisor: None,
        },
        hosted: false,
        members: Members::Inline(None),
        inspection: Inspection::EMPTY,
    };
}
