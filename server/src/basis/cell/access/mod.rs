//! Ordinary access preparation, audience and retained effect.
mod audience;
#[cfg(limen_cooperative)]
pub(crate) use audience::Audience;
#[cfg(limen_cooperative)]
pub(in crate::basis) use audience::SubjectSelection;
pub use audience::{AccessRequest, Rights};
mod preparation;
pub use preparation::AccessPreparation;
pub(in crate::basis::cell) use preparation::Preparation;
#[cfg(limen_cooperative)]
mod accepted;
#[cfg(limen_cooperative)]
pub(crate) use accepted::{AcceptedAccess, PreparedAccess};

mod record;
mod store;
#[cfg(any(limen_cooperative, test))]
pub use record::AccessConsumer;
pub use record::AccessId;
pub(in crate::basis::cell) use record::{AccessPhase, AccessRecord, AccessState};
pub use store::AccessStorage;
pub(in crate::basis::cell) use store::OrdinaryAccesses;

mod discovery;
pub use discovery::{AccessCursor, AccessDiscovery};
#[cfg(limen_cooperative)]
mod grant;
#[cfg(limen_cooperative)]
pub use grant::PhysicalGrant;
