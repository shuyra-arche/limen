//! Ordinary access preparation, audience and retained effect.
mod audience;
pub(crate) use audience::Audience;
pub use audience::UseRequest;
mod preparation;
pub use preparation::UseReceiver;
mod accepted;
pub(crate) use accepted::{AdoptedUse, UseCandidate};

mod record;
mod store;
pub use record::AccessConsumer;
pub use record::UseId;
pub(in crate::basis::cell) use record::{AccessPhase, AccessState, UseRecord};
pub(in crate::basis::cell) use store::OrdinaryAccesses;
pub use store::UseStorage;

mod discovery;
pub use discovery::{AccessCursor, AccessDiscovery};
mod authority;
pub(in crate::basis) use authority::DeriveSeal;
pub use authority::{CellPermit, Rights, derive_access};
mod snapshot;
