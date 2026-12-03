//! Actual external roots, source control, native leaf effects and their exact return.
mod association;
mod command;
mod custody;
mod group;
pub(crate) mod projection;
mod retirement;

use super::effect::EffectStorage;
use crate::basis::cell::table::CellPage;
use crate::basis::nest::Error;
use crate::metal::memory::mmu::treaty::external as native;
pub use association::{RequesterAssociation, RequesterControl, RequesterProgress, RequesterSlot};
pub use command::RequesterMembers;
pub use custody::{attach, attach_owned};
pub use group::{RequesterPairObservation, RequesterPeer};

/// The original native tree and its own leaf storage, with no directory of other roots.
pub struct Material {
    pub(crate) native: native::Custody<CellPage>,
    pub(crate) effects: EffectStorage<projection::Work, 1>,
}

/// Exact custody of one external Context in the original caller's prepaid position.
pub type Custody = super::context::Custody<Material>;
