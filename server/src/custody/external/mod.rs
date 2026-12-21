//! Actual external roots, source control, native leaf effects and their exact return.
mod access;
mod custody;
mod group;
mod link;
mod retirement;
pub(crate) mod view;

use super::effect::EffectStorage;
use crate::basis::mapping::Error;
use crate::basis::material::table::CellPage;
pub use access::{Port, RequesterMembers};
pub use custody::{attach_owned_provided, attach_provided};
pub use group::{RequesterPairObservation, RequesterPeer};
pub use link::{RequesterAssociation, RequesterControl, RequesterProgress, RequesterSlot};
use metal::memory::mmu::treaty::external as native;
pub use native::{
    RootSlot,
    source::{Provided, RequesterProvider},
};

/// The original native tree and its own leaf storage, with no directory of other roots.
pub struct Material {
    pub(crate) native: native::Custody<CellPage>,
    pub(crate) effects: EffectStorage<Option<metal::memory::mmu::external::usage::Leaf>, 1>,
    retired: bool,
}

/// Exact custody of one external Context in the original caller's prepaid position.
pub type Custody = super::Custody<Material>;
