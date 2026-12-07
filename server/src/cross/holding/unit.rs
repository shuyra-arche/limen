//! Unit inspection and grant delivery through the original installed Pend.
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle, LocalReceive},
        pend::{self, DeliveryMode, HOLDING_PINS, HoldingAccess},
        room::{self, Room},
        unit::{Pool, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        holding::HoldingSource,
        holding::SourceError,
        holding::{Admission, CAGE_AUTHORITY_TURNS},
    },
    metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnWorkspace},
};

/// Rejection of a Unit permit delivery to its original Cage receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Busy,
    Protection,
    Source(SourceError),
    Cage(crate::basis::cage::Error),
    Gone,
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        match error {
            TurnAcquireError::Busy => Self::Busy,
            TurnAcquireError::Capacity => Self::Acquire(error),
            TurnAcquireError::Context | TurnAcquireError::Empty => Self::Protection,
        }
    }
}

impl From<crate::basis::cage::Error> for Error {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Source(SourceError::Pend(error))
    }
}

/// Failure to resolve the exact existing Unit holding for one operation.
pub(in crate::cross) enum AuthorizationError {
    Source(SourceError),
    Denied,
}

pub(in crate::cross) fn authorize(
    source: &Admission<UnitPermit>,
    held: &mut TurnAccess<'_>,
    rights: UnitRights,
) -> Result<(UnitId, HoldingAccess<UnitPermit>), AuthorizationError> {
    let holding = source.holding(held).map_err(AuthorizationError::Source)?;
    let permit = holding
        .resolve(held)
        .map_err(|error| AuthorizationError::Source(error.into()))?;
    if !permit.rights().contains(rights) {
        return Err(AuthorizationError::Denied);
    }
    Ok((permit.unit(), holding))
}

pub(in crate::cross) fn with_permit<'a, Binding, Material, Supply, R, E>(
    units: &Pool<Binding, Material, Supply>,
    room: Option<&Room>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    rights: UnitRights,
    mode: TurnMode,
    operation: impl FnOnce(UnitId, &mut TurnAccess<'_>) -> Result<R, E>,
) -> Result<R, E>
where
    E: From<SourceError> + From<AuthorizationError> + From<TurnAcquireError> + From<room::Error>,
{
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 2 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    plan.insert(&units.state).expect("target Unit");
    if let Some(room) = room {
        room.check_scope(units.scope)?;
        plan.insert(&room.state).expect("original Room");
    }
    source.plan_authority(&mut plan)?;
    plan.acquire(mode, |held| {
        let (unit, _) = authorize(&source, held, rights)?;
        operation(unit, held)
    })?
}

/// Deliver an additional holding of the same branch to an exact Cage receiver.
pub fn share_permit_to_cage<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    deliver(units, source, owner, receive, DeliveryMode::Share, mode)
}

/// Move the original holding to an exact Cage receiver. Any subsequent use of
/// the released source position must revalidate its old generation.
pub fn transfer_permit_to_cage<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    deliver(units, source, owner, receive, DeliveryMode::Transfer, mode)
}

fn deliver<'a, Binding, Material, Supply>(
    units: &Pool<Binding, Material, Supply>,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    owner: &CageOwner,
    receive: LocalReceive,
    delivery: DeliveryMode,
    mode: TurnMode,
) -> Result<LocalHandle, Error> {
    let receiver = owner.delivery(receive)?;
    let source = source.into().discover()?;
    let mut work = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 1 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    receiver.plan(&mut plan);
    source.plan_authority(&mut plan)?;
    plan.acquire(mode, |held| {
        let source = source.holding(held)?;
        if source.resolve(held)?.unit().scope() != units.scope {
            return Err(Error::Gone);
        }
        Ok(receiver.deliver(held, source, delivery)?)
    })?
}
