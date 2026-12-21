//! Concrete native Internal usage, custody and execution-source contracts.
mod custody;
pub(crate) mod fault;
mod issuer;
pub(crate) mod link;
mod retirement;
mod root;
pub(crate) mod view;
pub use custody::Custody;
pub use issuer::{ReserveIssuer, settle_flat_recovery_source};
pub use link::{
    Binding, DeckSlot, PreparedSharedOffer, Progress, SharedAssociations, SharedPeers, Source, Use,
};
pub use root::RootCustody;
pub use view::Effects;

pub(crate) fn range(range: limen_treaty::model::NestRange) -> metal::model::InternalRange {
    use metal::model::{InternalAddress, InternalRange};
    InternalRange::new(
        InternalAddress::new(range.start().get()),
        InternalAddress::new(range.end().get()),
    )
    .expect("nonempty original range")
}
