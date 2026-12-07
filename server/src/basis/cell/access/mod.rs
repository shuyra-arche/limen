//! Ordinary access preparation, audience and retained effect.
mod audience;
pub use audience::AccessRequest;
pub(crate) use audience::Audience;
mod preparation;
pub use preparation::AccessPreparation;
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
pub(in crate::basis) use authority::DeriveSeal;
pub use authority::{CellPermit, Rights, derive_access};
mod snapshot;
