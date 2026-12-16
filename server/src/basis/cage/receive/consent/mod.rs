//! Exact offers, independent consent positions and grouped receipt settlement.
use crate::basis::pend::Error;
use crate::utils::{
    identity::treaty::{Generation, LocalPosition, Outcome, Use},
    sync::treaty::TurnLock,
};

// A claimed receiver owns its installation. A claimed sender owns ().
// Neither can hand the position to a second owner by forgetting a result.
type State<P, R, M = ()> = LocalPosition<Outcome<P, R>, Option<M>>;

/// Independently claimed, prepaid result position. A group sender needs
/// only a history, while a recipient supplies an actual installation.
pub struct Receive<P, R, M = ()>(TurnLock<State<P, R, M>>);

impl<P, R, M> Receive<P, R, M> {
    pub const fn new() -> Self {
        Self(TurnLock::new(LocalPosition {
            generation: None,
            audience: None,
            state: Outcome::Vacant,
        }))
    }

    fn appoint(&self, material: M) -> Result<(), Error> {
        self.0.acquire(|position| {
            if position.audience.is_some() {
                return Err(Error::Installed);
            }
            position.audience = Some(material);
            Ok(())
        })?
    }
}

impl<P, R, M> Default for Receive<P, R, M> {
    fn default() -> Self {
        Self::new()
    }
}

fn reserve<P, R, M>(state: &mut State<P, R, M>, pending: P) -> Result<Generation, Error> {
    if !matches!(state.state, Outcome::Vacant) {
        return Err(Error::Installed);
    }
    let generation = state.next_generation().ok_or(Error::IdentityExhausted)?;
    state.advance(generation, Outcome::Pending(pending));
    Ok(generation)
}

mod issuer;
mod receiver;

pub(in crate::basis) use issuer::ReceiveSeal;
pub use issuer::{Group, Issuer, Offer};
pub use receiver::{Consent, Handle, Receiver, Revoker, Target};

/// Finite policy bound for one atomic group. The caller supplies the actual
/// Turn capacity for every receiver, issuer, and resource participant.
pub const MAX_RECEIVERS: usize = 10;

/// One founding receipt joins its receiving position, original Node, Origin,
/// and the edge supply used by registered effects. A root has no ancestors.
pub(crate) const RECEIPT_TURNS: usize = 4;
pub(crate) const RECEIPT_PINS: usize = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IssueId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ReceiveId {
    slot: usize,
    generation: Generation,
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Terms<Source, Permit> {
    source: Source,
    permit: Permit,
}

#[cfg(test)]
#[path = "../../../../../tests/basis/cage/consent.rs"]
mod tests;
