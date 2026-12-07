//! Compile-time qualifications at the Basis composition boundary.
//! These relationships carry no runtime state or authority records.

mod sealed {
    pub trait Seal<Permit> {}
    pub trait Receive {}
}

// A qualification is not a Permit trait. Only the listed private constructor
// types can authorize a checked child for their particular domain.
pub(super) trait Seal<Permit>: sealed::Seal<Permit> {}

impl<Permit, S: sealed::Seal<Permit>> Seal<Permit> for S {}

impl sealed::Seal<super::cage::CageBind> for super::cage::DeriveSeal {}
impl sealed::Seal<super::cell::CellPermit> for super::cell::DeriveSeal {}
impl sealed::Seal<super::copy::Permit> for super::copy::DeriveSeal {}
impl sealed::Seal<super::flat::FlatPermit> for super::flat::DeriveSeal {}
impl sealed::Seal<super::nest::NestReserve> for super::nest::DeriveSeal {}
impl sealed::Seal<super::nest::ContextPermit> for super::nest::ContextDeriveSeal {}
impl sealed::Seal<super::pend::ShutPermit> for super::pend::DeriveSeal {}
impl sealed::Seal<super::sign::SignPermit> for super::sign::DeriveSeal {}
impl sealed::Seal<super::unit::UnitPermit> for super::unit::DeriveSeal {}

// A Cage receive owner binds the complete receiving operation.
pub(super) trait Receive: sealed::Receive {}
impl<S: sealed::Receive> Receive for S {}
impl sealed::Receive for super::cage::ReceiveSeal {}
