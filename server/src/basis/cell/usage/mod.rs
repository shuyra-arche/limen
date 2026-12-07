//! Ordinary access preparation, audience and retained effect.
mod audience;
pub(crate) use audience::Audience;
pub use audience::UseRequest;
mod issue;
pub use issue::UseReceiver;
mod adoption;
pub(crate) use adoption::{AdoptedUse, UseCandidate};

mod record;
mod store;
pub use record::UseConsumer;
pub use record::UseId;
pub(in crate::basis::cell) use record::{UsePhase, UseRecord, UseState};
pub(in crate::basis::cell) use store::OrdinaryAccesses;
pub use store::UseStorage;

mod discovery;
pub use discovery::{UseCursor, UseDiscovery};
mod authority;
pub(in crate::basis) use authority::DeriveSeal;
pub use authority::{CellPermit, Rights, derive_access};
mod snapshot;
