//! Independent resident supplies and attachment to their native executors.
use super::{Error, dispatch::dispatcher};
use crate::{
    basis::room::{Occupancy, Room},
    metal::{
        processor::treaty::{DispatchSet, LocalExecution, ProcessorId},
        sync::treaty::{TurnAcquireError, turn_capacity},
    },
};

#[cfg(limen_target)]
use super::{KernelBinding, UnitPool, termination::settlement_nodes};
#[cfg(limen_target)]
use crate::{
    basis::{
        room::{Admissions, Participants},
        unit::{self, KernelProfile, Stacks, UnitRecord, Units},
    },
    metal::processor::treaty::{self, Dispatchers, Major},
};
#[cfg(limen_target)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstablishError {
    WrongProcessor,
    Unsupported,
    SettlementSupply,
    Storage,
}

/// The original handoff and independent supplies, returned before ownership.
#[cfg(limen_target)]
pub struct EstablishFailure<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize = 2,
> {
    pub major: Major,
    pub stacks: &'static mut Stacks<STACKS>,
    pub records: &'static mut [UnitRecord<KernelBinding>],
    pub admissions: &'static mut Admissions<ADMISSIONS>,
    pub participants: &'static mut Participants<PARTICIPANTS>,
    pub dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
    pub reason: EstablishError,
}

/// Establish independent resident supplies on the original native major.
///
/// The major's permanent ordinary Executor and node supply give this Room
/// a settlement path before any Unit publishes or any dispatcher attaches.
/// Terminal settlement can run on that executor without Room participation.
/// There is no processor removal in this profile. Every attached worker
/// must independently be able to perform the largest terminal commit.
#[cfg(limen_target)]
pub fn establish<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
    major: Major,
    profile: KernelProfile,
    stacks: &'static mut Stacks,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
) -> Result<(UnitPool, Room, DispatchSet<Occupancy>), EstablishFailure<ADMISSIONS, PARTICIPANTS>> {
    establish_with_stacks(
        major,
        profile,
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    )
}

/// Establish a Unit pool using the platform's actual prepaid stack count.
#[cfg(limen_target)]
pub fn establish_with_stacks<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize,
>(
    major: Major,
    profile: KernelProfile,
    stacks: &'static mut Stacks<STACKS>,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
) -> Result<
    (UnitPool, Room, DispatchSet<Occupancy>),
    EstablishFailure<ADMISSIONS, PARTICIPANTS, STACKS>,
> {
    // Both profiles allow an original Cage. Reserve the largest possible
    // joint terminal plan independently of the smaller publication plan.
    let settlement_nodes = settlement_nodes(profile == KernelProfile::Context, true);
    let reason = if !major.is_current() {
        Some(EstablishError::WrongProcessor)
    } else if !treaty::cooperative_ready() {
        Some(EstablishError::Unsupported)
    } else if !treaty::can_switch() || !turn_capacity().is_some_and(|n| n >= settlement_nodes) {
        Some(EstablishError::SettlementSupply)
    } else if STACKS == 0
        || !Units::accepts(records)
        || !admissions.accepts()
        || !participants.accepts()
    {
        Some(EstablishError::Storage)
    } else {
        None
    };
    if let Some(reason) = reason {
        return Err(EstablishFailure {
            major,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
            reason,
        });
    }
    let units = Units::new(stacks, records, super::current::start);
    let dispatchers = dispatchers.bind();
    let room = Room::new(
        units.scope(),
        dispatchers.identity(),
        settlement_nodes,
        admissions,
        participants,
    );
    Ok((unit::Pool::new(units, profile), room, dispatchers))
}

/// Attach the current Executor from its permanent dispatcher stack.
pub fn attach(room: &Room, dispatchers: &DispatchSet<Occupancy>) -> Result<(), Error> {
    let (id, _) = qualify_attachment(room, dispatchers)?;
    room.state.acquire(|room| room.attach(id))??;
    Ok(())
}

pub(super) fn qualify_attachment(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), Error> {
    let local = dispatcher(room, dispatchers)?;
    if turn_capacity().ok_or(Error::Protection)? < room.settlement_nodes {
        return Err(TurnAcquireError::Capacity.into());
    }
    Ok(local)
}
