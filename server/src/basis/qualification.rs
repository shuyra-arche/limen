//! Compile-time qualifications at the Basis composition boundary.
//! These relationships carry no runtime state or authority records.

mod sealed {
    pub trait Seal<Permit> {}
    pub trait Receive {}
    pub trait RevokeReceived {}
    pub trait PayloadReceive {}
    pub trait HoldingOwner {}
    pub trait Issue<Permit> {}
    pub trait Publication {}
    pub trait Founding<Object, Permit> {}
    pub trait Private<Permit> {}
}

// A qualification is not a Permit trait. Only the listed private constructor
// types can authorize a checked child for their particular domain.
pub(super) trait Seal<Permit>: sealed::Seal<Permit> {}

impl<Permit, S: sealed::Seal<Permit>> Seal<Permit> for S {}

impl sealed::Seal<super::cage::CageId> for super::cage::DeriveSeal {}
impl sealed::Seal<super::material::CellPermit> for super::material::DeriveSeal {}
impl sealed::Seal<super::copy::Permit> for super::copy::DeriveSeal {}
impl sealed::Seal<super::hold::FlatPermit> for super::hold::DeriveSeal {}
impl sealed::Seal<super::mapping::NestReserve> for super::mapping::DeriveSeal {}
impl sealed::Seal<super::mapping::DeckPermit> for super::mapping::DeckDeriveSeal {}
impl sealed::Seal<super::pend::ShutPermit> for super::pend::DeriveSeal {}
impl sealed::Seal<super::pend::role::RolePermit> for super::pend::role::DeriveSeal {}
impl sealed::Seal<super::sign::SignPermit> for super::sign::DeriveSeal {}
impl sealed::Seal<super::unit::UnitPermit> for super::unit::DeriveSeal {}

// A Cage receive owner binds the complete receiving operation.
pub(super) trait Receive: sealed::Receive {}
impl<S: sealed::Receive> Receive for S {}
impl sealed::Receive for super::cage::ReceiveSeal {}

// Independent issuance is not a child derivation qualification.
pub(super) trait Issue<Permit>: sealed::Issue<Permit> {}
impl<Permit, S: sealed::Issue<Permit>> Issue<Permit> for S {}

impl sealed::Issue<super::cage::CageId> for super::cage::IssueSeal {}
impl sealed::Issue<super::material::CellPermit> for super::material::IssueSeal {}
impl sealed::Issue<super::material::direct::Permit> for super::material::direct::IssueSeal {}
impl sealed::Issue<super::copy::Permit> for super::copy::IssueSeal {}
impl sealed::Issue<super::hold::FlatPermit> for super::hold::IssueSeal {}
impl sealed::Issue<super::mapping::NestReserve> for super::mapping::IssueSeal {}
impl sealed::Issue<super::mapping::DeckPermit> for super::mapping::DeckIssueSeal {}
impl sealed::Issue<super::pend::ShutPermit> for super::pend::IssueSeal {}
impl sealed::Issue<super::unit::UnitPermit> for super::unit::IssueSeal {}

impl sealed::Issue<super::mapping::delivery::Push> for super::mapping::delivery::IssueSeal {}
impl sealed::Issue<super::mapping::delivery::Pull> for super::mapping::delivery::IssueSeal {}

// Only Cage creates the lexical founding scope of its exact Origin.
pub(super) trait Publication: sealed::Publication {}
impl<S: sealed::Publication> Publication for S {}
impl sealed::Publication for super::cage::PublicationSeal {}

// Founding is qualified by both the actual object and its permit family.
pub(super) trait Founding<Object, Permit>: sealed::Founding<Object, Permit> {}
impl<Object, Permit, S: sealed::Founding<Object, Permit>> Founding<Object, Permit> for S {}

impl sealed::Founding<super::pend::role::Target, super::pend::role::RolePermit>
    for super::pend::role::FoundingSeal
{
}

impl<const N: usize> sealed::Founding<super::copy::QueueOwner<N>, super::copy::Permit>
    for super::copy::FoundingSeal
{
}
impl<const N: usize> sealed::Founding<super::sign::TickOwner<N>, super::sign::SignPermit>
    for super::sign::FoundingSeal
{
}
impl sealed::Founding<super::mapping::NestOwner, super::mapping::NestId>
    for super::mapping::FoundingSeal
{
}
impl sealed::Founding<super::mapping::NestOwner, super::mapping::DeckPermit>
    for super::mapping::DeckFoundingSeal
{
}
impl sealed::Founding<super::unit::UnitCustody, super::unit::UnitPermit>
    for super::unit::founding::FoundingSeal
{
}
impl sealed::Founding<super::hold::RecoverableObject, super::hold::RecoveryPermit>
    for super::hold::FoundingSeal
{
}

impl<S: Send + 'static>
    sealed::Founding<super::pend::pair::Relation<S>, super::pend::pair::Grant<S>>
    for super::pend::pair::FoundingSeal
{
}

impl sealed::Receive for super::cage::consent::ReceiveSeal {}
// A delivery destination alone cannot revoke the installed branch.
pub(super) trait RevokeReceived: sealed::RevokeReceived {}
impl<S: sealed::RevokeReceived> RevokeReceived for S {}
impl sealed::RevokeReceived for super::cage::consent::ReceiveSeal {}
impl sealed::Issue<super::hold::data::Spec> for super::hold::EvidenceIssueSeal {}

// Private roots belong to the exact owner retaining their retirement duty.
pub(super) trait Private<Permit>: sealed::Private<Permit> {}
impl<Permit, S: sealed::Private<Permit>> Private<Permit> for S {}
impl sealed::Private<super::hold::FlatPermit> for super::copy::PrivateSeal {}
impl sealed::Private<super::material::CellPermit> for super::copy::PrivateSeal {}

// Copy's two-root Payload is one distinct receiving contract.
pub(super) trait PayloadReceive: sealed::PayloadReceive {}
impl<S: sealed::PayloadReceive> PayloadReceive for S {}
impl sealed::PayloadReceive for super::cage::PayloadReceiveSeal {}

// Only real installed-position owners may implement the Pend storage contract.
pub(super) trait HoldingOwner: sealed::HoldingOwner {}
impl<S: sealed::HoldingOwner> HoldingOwner for S {}
impl<P: 'static> sealed::HoldingOwner for super::pend::HoldingSlot<P> {}
impl sealed::HoldingOwner for super::cage::CageStorage {}
impl<S: Send + 'static, P: Copy + Send + Sync> sealed::HoldingOwner
    for super::cage::consent::Target<S, P>
{
}

#[cfg(test)]
#[path = "../../tests/basis/qualification.rs"]
mod tests;
