//! Ordinary access preparation, audience and retained effect.
mod audience;
pub use audience::AccessRequest;
pub(crate) use audience::Audience;
mod preparation;
pub use preparation::AccessPreparation;
pub(in crate::basis::cell) use preparation::PreparationSource;
mod accepted;
pub(crate) use accepted::{AcceptedAccess, PreparedAccess};

mod record;
mod store;
pub use record::AccessConsumer;
pub use record::AccessId;
pub(in crate::basis::cell) use record::{AccessPhase, AccessRecord, AccessState};
pub use store::AccessStorage;
pub(in crate::basis::cell) use store::OrdinaryAccesses;

mod discovery;
pub use discovery::{AccessCursor, AccessDiscovery};
mod authority;
pub use authority::{CellPermit, PhysicalGrant, Rights, derive_access};
