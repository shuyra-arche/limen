//! General Cell multi-Use storage, publication, discovery and acceptance.
mod issue;
pub use issue::UseReceiver;
mod adoption;
pub(crate) use adoption::{AdoptedUse, UseCandidate};
mod record;
mod store;
pub(in crate::basis::cell) use store::OrdinaryAccesses;
pub use store::UseStorage;
mod discovery;
pub use discovery::{UseCursor, UseDiscovery};
mod snapshot;

#[cfg(test)]
pub(in crate::basis::cell) use record::UseState;
