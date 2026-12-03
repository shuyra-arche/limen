//! Ordinary access preparation, audience and retained effect.
mod audience;
#[cfg(any(limen_target, test))]
pub(crate) use audience::Audience;
#[cfg(any(limen_target, test))]
pub(in crate::basis) use audience::SubjectSelection;
pub use audience::{AccessRequest, Rights};
mod preparation;
pub use preparation::AccessPreparation;
pub(in crate::basis::cell) use preparation::Preparation;
#[cfg(any(limen_target, test))]
mod accepted;
#[cfg(any(limen_target, test))]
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
#[cfg(any(limen_target, test))]
mod grant;
#[cfg(any(limen_target, test))]
pub use grant::PhysicalGrant;
