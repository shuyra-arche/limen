//! Concrete native Internal usage, custody and execution-source contracts.
pub(crate) mod association;
mod custody;
mod issuer;
pub(crate) mod projection;
mod retirement;
pub use association::{Binding, ContextSlot, PreparedSharedOffer, Progress, Source, Use};
pub use custody::Custody;
pub use issuer::{ReserveIssuer, settle_flat_recovery_source};
pub use projection::Effects;
pub use retirement::RootCustody;

pub(crate) fn range(range: limen_treaty::model::NestRange) -> limen_treaty::model::InternalRange {
    use limen_treaty::model::{InternalAddress, InternalRange};
    InternalRange::new(
        InternalAddress::new(range.start().get()),
        InternalAddress::new(range.end().get()),
    )
    .expect("nonempty original range")
}
