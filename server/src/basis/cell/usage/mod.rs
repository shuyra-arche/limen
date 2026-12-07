//! Access identity, record and audience contract shared by Cell material forms.
pub(super) mod audience;
pub(crate) use audience::Audience;
pub use audience::UseRequest;
mod record;
pub use record::{UseConsumer, UseId};
pub(super) use record::{UsePhase, UseRecord};
