//! One checked child admission, borrowed from its original protected Turn.
//!
//! The closed set of construction qualifications belongs to the Basis
//! composition boundary. Neither Pend nor Cage interprets domain rights,
//! and no other owner can construct the private qualification of a domain.

use super::pend::HoldingAccess;
use crate::metal::sync::treaty::TurnAccess;

mod sealed {
    pub trait Seal<Permit> {}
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

/// Private preparation, not a new holding, reference, or published authority.
/// The original Turn cannot be returned while this admission remains live.
#[must_use]
pub(super) struct Derivation<'a, 'turn, Permit: 'static> {
    held: &'a mut TurnAccess<'turn>,
    source: HoldingAccess<Permit>,
    narrowed: Permit,
}

impl<'a, 'turn, Permit: 'static> Derivation<'a, 'turn, Permit> {
    pub(super) fn new(
        held: &'a mut TurnAccess<'turn>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
        _seal: impl Seal<Permit>,
    ) -> Self {
        Self {
            held,
            source,
            narrowed,
        }
    }

    pub(super) fn held(&mut self) -> &mut TurnAccess<'turn> {
        self.held
    }

    pub(super) fn into_parts(self) -> (&'a mut TurnAccess<'turn>, HoldingAccess<Permit>, Permit) {
        (self.held, self.source, self.narrowed)
    }

    // Synthetic Pend, wrong-type delivery, and Flat depth fixtures test
    // settlement without adding a production domain admission operation.
    #[cfg(test)]
    pub(super) fn fixture(
        held: &'a mut TurnAccess<'turn>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
    ) -> Self {
        Self {
            held,
            source,
            narrowed,
        }
    }
}
