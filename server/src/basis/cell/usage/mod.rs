//! Access identity and audience contract shared by Cell material forms.
pub(super) mod audience;
pub(crate) use audience::Audience;
pub use audience::UseRequest;
mod record;
pub(super) use record::UsePhase;
pub use record::{UseConsumer, UseId};
