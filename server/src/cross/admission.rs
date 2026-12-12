//! Admit the exact live Unit to its Room under both owners' Turns.
use crate::cross::continuation::{UnitPool, with_unit_room};
use crate::cross::holding::{
    SourceError,
    unit::{AuthorizationError, with_permit},
};
use crate::{
    basis::{
        room::{self, AdmissionId, Class, Processors, Room, RoomState},
        unit::{self, KernelBinding, Pool, Records, UnitId, UnitPermit, UnitRights},
    },
    cross::holding::HoldingSource,
    utils::sync::treaty::{TurnAcquireError, TurnMode},
};

/// The exact admission or its original authorization did not qualify.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Denied,
    Busy,
    Capacity,
    IdentityExhausted,
    Gone,
    UnitNotLive,
    Protection,
    Unsupported,
    Unit(unit::Error),
    Room(room::Error),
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

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        match error {
            room::Error::Acquire(error) => error.into(),
            room::Error::Busy => Self::Busy,
            room::Error::Capacity => Self::Capacity,
            room::Error::IdentityExhausted => Self::IdentityExhausted,
            room::Error::Gone => Self::Gone,
            room::Error::Unsupported => Self::Unsupported,
            other => Self::Room(other),
        }
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        match error {
            unit::Error::Acquire(error) => error.into(),
            unit::Error::Gone => Self::Gone,
            unit::Error::NotLive => Self::UnitNotLive,
            other => Self::Unit(other),
        }
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<AuthorizationError> for Error {
    fn from(error: AuthorizationError) -> Self {
        match error {
            AuthorizationError::Source(error) => Self::Source(error),
            AuthorizationError::Denied => Self::Denied,
        }
    }
}

pub fn submit<Entry, Native, Material, Supply>(
    units: &Pool<KernelBinding<Entry, Native>, Material, Supply>,
    room: &Room,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    with_unit_room(units, room, |units, room| submit_held(units, room, unit))
}

pub(crate) fn submit_held<Entry, Native, Material, Supply>(
    units: &mut Records<KernelBinding<Entry, Native>, Material, Supply>,
    room: &mut RoomState,
    unit: UnitId,
) -> Result<AdmissionId, Error> {
    let binding = units.live_binding(unit)?;
    use crate::basis::unit::Affinity;
    let processors = match (&binding.extension, binding.affinity) {
        (Some(lease), _) => {
            let (original, peer) = lease.supply().processors();
            Processors::Qualified(original, peer)
        }
        (None, Affinity::Fixed(original)) => Processors::Qualified(original, None),
        (None, Affinity::Any) => Processors::Any,
        #[cfg(limen_target)]
        (None, Affinity::Paired { original, peer }) => Processors::Qualified(original, Some(peer)),
    };
    Ok(room.submit(unit, processors, binding.class)?)
}

pub fn submit_with_permit<'a, Entry, Native, Material, Supply>(
    units: &Pool<KernelBinding<Entry, Native>, Material, Supply>,
    room: &Room,
    source: impl Into<HoldingSource<'a, UnitPermit>>,
    mode: TurnMode,
) -> Result<AdmissionId, Error> {
    with_permit(
        units,
        Some(room),
        source,
        UnitRights::SUBMIT,
        mode,
        |unit, held| {
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("Unit and Room");
            submit_held(units, room, unit)
        },
    )
}

/// Release an exact Ready admission of an ordinary cooperative Unit.
/// The Unit retains its stack, original bindings and any settled return.
/// Dispatch under a later admission checks the original execution environment.
pub fn withdraw_ready(
    units: &UnitPool,
    room: &Room,
    unit: UnitId,
    admission: AdmissionId,
) -> Result<(), Error> {
    with_unit_room(units, room, |units, room| {
        let started = room.ready_started(unit, admission)?;
        let (binding, continuation) = units.live(unit)?;
        if binding.class != Class::Ordinary || binding.extension.is_some() {
            return Err(Error::Unsupported);
        }
        if binding.fault().is_some() {
            return Err(Error::Unsupported);
        }
        // The exact Ready placement under both Turns excludes native writes
        // and a concurrent entry. Async recovery belongs to its original admission.
        if unsafe { continuation.suspended() } {
            return Err(Error::Unsupported);
        }
        if started {
            units.retain_stack(unit).expect("validated live Unit");
        }
        room.cancel_ready(unit).expect("validated exact Ready");
        Ok(())
    })
}

#[cfg(limen_target)]
use crate::{
    basis::pend::HoldingAccess, cross::continuation::Current, units::request::StartupRoute,
};

/// The sealed service dependency carried by K. This is not a Submit
/// authority. The real Current, holding and Route are checked on every try.
#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub struct FirstUser {
    pub(crate) user: UnitId,
    pub(crate) service: StartupRoute,
}

#[cfg(limen_target)]
impl FirstUser {
    /// Admit ordinary recovery and service work after K actually runs.
    pub fn open_services(self, current: &Current) -> Result<(), Error> {
        let occupancy = current.occupancy().map_err(|_| Error::Denied)?;
        current
            .room
            .state
            .acquire(|room| room.open_services(occupancy))??;
        Ok(())
    }

    pub fn submit(
        self,
        current: &Current,
        authority: HoldingAccess<UnitPermit>,
    ) -> Result<AdmissionId, Error> {
        use crate::{
            basis::pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
            cross::holding::unit::authorize,
            utils::sync::treaty::TurnWorkspace,
        };
        let occupancy = current.occupancy().map_err(|_| Error::Denied)?;
        let service = self
            .service
            .discover(current.units, self.user)
            .map_err(|_| Error::Denied)?;
        let authority = HoldingSource::from(authority).discover()?;
        let mut workspace = TurnWorkspace::<{ 3 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        service.plan(&mut plan).map_err(|_| Error::Denied)?;
        authority.plan_authority(&mut plan)?;
        plan.include(&current.units.state);
        plan.include(&current.room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let (user, _) = authorize(&authority, held, UnitRights::SUBMIT)?;
            if user != self.user {
                return Err(Error::Denied);
            }
            service.check(held, user).map_err(|_| Error::Denied)?;
            let (units, room) = held
                .access_pair(&current.units.state, &current.room.state)
                .expect("startup owners");
            room.submit_first_user(occupancy, user, |room| submit_held(units, room, user))
        })?
    }
}
