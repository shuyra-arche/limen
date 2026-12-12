//! The Unit's original continuation and terminal settlement.
mod buffer;
pub(in crate::cross) mod current;
pub mod ending;
pub use buffer::BootOutput;
pub(crate) use buffer::UserOutput;
#[cfg(limen_target)]
mod segment;
#[cfg(limen_target)]
pub(in crate::cross) mod user;
pub use current::{Current, UserStep};

use {
    crate::{
        basis::{
            room::{self, Occupancy, Room},
            unit,
        },
        utils::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
    },
    metal::processor::treaty::{self, DispatchSet, Dispatcher, LocalExecution, ProcessorId},
};

/// Failure to observe or re-admit a particular native continuation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Room(room::Error),
    Unit(unit::Error),
    Protection,
    Gone,
    Unsupported,
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<room::Error> for Error {
    fn from(error: room::Error) -> Self {
        Self::Room(error)
    }
}

impl From<unit::Error> for Error {
    fn from(error: unit::Error) -> Self {
        Self::Unit(error)
    }
}

pub(in crate::cross) type Entry = fn(&mut Current) -> u64;

pub(in crate::cross) const fn settlement_nodes(has_nest: bool, has_cage: bool) -> usize {
    2 + has_nest as usize + has_cage as usize
}
pub(in crate::cross) fn with_unit_room<B, M, S, R, E>(
    units: &unit::Pool<B, M, S>,
    room: &room::Room,
    operation: impl FnOnce(&mut unit::Records<B, M, S>, &mut room::RoomState) -> Result<R, E>,
) -> Result<R, E>
where
    E: From<TurnAcquireError> + From<room::Error>,
{
    room.check_scope(units.scope)?;
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("Unit owner");
    plan.insert(&room.state).expect("Room owner");
    // Returning from a Unit must be able to commit its terminal leave
    // under contention. Queue in canonical order before changing either owner.
    plan.acquire(TurnMode::Slow, |held| {
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("complete Unit and Room plan");
        operation(units, room)
    })?
}

/// The original service owner joins final User authorization. A Ready
/// withdrawal changes the admission but never replaces this relationship.
#[cfg(limen_target)]
pub(crate) trait FirstEnter: Sync {
    fn authorize(&self, current: &Current, step: &UserStep) -> Result<(), Error>;
}

/// A trusted image and its same-image routed call entry, fixed before publication.
/// Funded execution admits only intrinsic controls.
#[derive(Clone, Copy)]
pub struct UserProgram {
    #[cfg(limen_target)]
    pub(crate) initial: Option<&'static dyn FirstEnter>,
    pub(crate) image: treaty::user::Image,
    pub(crate) route: Option<fn(&Current, u64, [u64; 6]) -> [u64; 3]>,
}

/// Immutable source of a Unit's first instruction.
#[derive(Clone, Copy)]
pub enum ExecutionEntry {
    Kernel(Entry),
    User8004(UserProgram),
    #[cfg(limen_target)]
    FundedPeer(FundedPeerEntry),
}

#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub struct FundedPeerEntry {
    pub(in crate::cross) home: crate::basis::nest::LinkId,
    pub(in crate::cross) body: FundedPeerBody,
    pub(in crate::cross) tail: core::time::Duration,
}

#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub(in crate::cross) enum FundedPeerBody {
    Kernel(fn() -> u64),
    User(&'static treaty::user::Image),
}

// A paid peer needs only its retained home's identity, not a
// second table owner. Keep the common saved entry and Unit record bounded
// by the already supported User image.
#[cfg(limen_target)]
const _: () =
    assert!(core::mem::size_of::<FundedPeerEntry>() <= core::mem::size_of::<treaty::user::Image>());

/// The Unit's admitted entry and placement.
pub type KernelBinding =
    unit::KernelBinding<ExecutionEntry, crate::cross::custody::internal::Binding>;

/// The Unit owner for trusted cooperative entries.
pub type UnitPool = unit::KernelPool<KernelBinding>;

pub(crate) fn check_dispatchers(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(), Error> {
    if room.dispatchers != dispatchers.identity() {
        return Err(Error::Protection);
    }
    Ok(())
}

pub(in crate::cross) fn local(
    records: &'static [Dispatcher<Occupancy>],
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    treaty::try_current_processor().ok_or(Error::Protection)?;
    treaty::current(records).ok_or(Error::Unsupported)
}

/// A local native stopped-window path is available on the current Processor.
pub(in crate::cross) fn check_funded_local() -> Result<ProcessorId, Error> {
    if !treaty::stop_ready() {
        return Err(Error::Protection);
    }
    treaty::try_current_processor().ok_or(Error::Protection)
}
