//! Establish independent resident supplies on the original native major.
use crate::{
    basis::room::{Occupancy, Room},
    cross::occupancy::entry::start,
};
use crate::{
    cross::{
        continuation::settlement_nodes,
        continuation::{KernelBinding, UnitPool},
    },
    custody::internal::Binding,
};
use {
    crate::basis::{
        room::{Admissions, Participants},
        unit::{self, KernelProfile, Stacks, UnitRecord, Units},
    },
    metal::processor::treaty::{self, Dispatchers, InitialEntry},
};
use {crate::utils::sync::treaty::turn_capacity, metal::processor::treaty::DispatchSet};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EstablishError {
    WrongProcessor,
    WrongHandoff,
    Unsupported,
    SettlementSupply,
    Storage,
}

/// The original handoff and independent supplies, returned before ownership.
pub struct EstablishFailure<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize = 2,
    const D: usize = PARTICIPANTS,
> {
    /// The original entry qualification is returned on rejection.
    pub major: InitialEntry,
    pub stacks: &'static mut Stacks<STACKS>,
    pub records: &'static mut [UnitRecord<KernelBinding>],
    pub admissions: &'static mut Admissions<ADMISSIONS>,
    pub participants: &'static mut Participants<PARTICIPANTS>,
    pub dispatchers: &'static mut Dispatchers<Occupancy, D>,
    pub reason: EstablishError,
}

/// Establish independent resident supplies on the original native major.
///
/// The major's permanent ordinary Executor and node supply give this Room
/// a settlement path before any Unit publishes or any dispatcher attaches.
/// Terminal settlement can run on that executor without Room participation.
/// There is no processor removal in this profile. Every attached worker
/// must independently be able to perform the largest terminal commit.
pub fn establish<const ADMISSIONS: usize, const PARTICIPANTS: usize>(
    initial: InitialEntry,
    profile: KernelProfile,
    stacks: &'static mut Stacks,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, PARTICIPANTS>,
) -> Result<(UnitPool, Room, DispatchSet<Occupancy>), EstablishFailure<ADMISSIONS, PARTICIPANTS>> {
    establish_with_stacks(
        initial,
        profile,
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    )
}

/// Establish a Unit pool using the platform's actual prepaid stack count.
pub fn establish_with_stacks<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize,
    const D: usize,
>(
    initial: InitialEntry,
    profile: KernelProfile,
    stacks: &'static mut Stacks<STACKS>,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, D>,
) -> Result<
    (UnitPool, Room, DispatchSet<Occupancy>),
    EstablishFailure<ADMISSIONS, PARTICIPANTS, STACKS, D>,
> {
    establish_qualified(
        initial,
        Start::Early(profile),
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    )
}

/// Establish the Deck profile on the same Major that owns the actual
/// installed root. A rejection returns every original, still-unused supply.
pub fn establish_in<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize,
    const D: usize,
>(
    initial: InitialEntry,
    binding: Binding,
    stacks: &'static mut Stacks<STACKS>,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, D>,
) -> Result<
    (UnitPool, Room, DispatchSet<Occupancy>),
    EstablishFailure<ADMISSIONS, PARTICIPANTS, STACKS, D>,
> {
    establish_qualified(
        initial,
        Start::Installed(binding),
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    )
}

enum Start {
    Early(KernelProfile),
    Installed(Binding),
}

fn establish_qualified<
    const ADMISSIONS: usize,
    const PARTICIPANTS: usize,
    const STACKS: usize,
    const D: usize,
>(
    initial: InitialEntry,
    admission: Start,
    stacks: &'static mut Stacks<STACKS>,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<ADMISSIONS>,
    participants: &'static mut Participants<PARTICIPANTS>,
    dispatchers: &'static mut Dispatchers<Occupancy, D>,
) -> Result<
    (UnitPool, Room, DispatchSet<Occupancy>),
    EstablishFailure<ADMISSIONS, PARTICIPANTS, STACKS, D>,
> {
    let profile = match &admission {
        Start::Early(profile) => *profile,
        Start::Installed(_) => KernelProfile::Deck,
    };
    let deck = match admission {
        Start::Early(_) => None,
        Start::Installed(binding) => Some(binding.deck()),
    };
    let ready = || match admission {
        Start::Early(_) => treaty::cooperative_ready(),
        Start::Installed(binding) => {
            super::current(binding).is_ok_and(|context| treaty::cooperative_ready_in(Some(context)))
        }
    };
    // Both profiles allow an original Cage. Reserve the largest possible
    // joint terminal plan independently of the smaller publication plan.
    let settlement_nodes = settlement_nodes(profile == KernelProfile::Deck, true);
    let reason = if !initial.is_current() {
        Some(EstablishError::WrongProcessor)
    } else if !ready() {
        Some(EstablishError::Unsupported)
    } else if !treaty::can_switch() || !turn_capacity().is_some_and(|n| n >= settlement_nodes) {
        Some(EstablishError::SettlementSupply)
    } else if D == 0
        || PARTICIPANTS < D
        || STACKS == 0
        || !stacks.allows(deck)
        || !dispatchers.complete()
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
            major: initial,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
            reason,
        });
    }
    let units = Units::new(stacks, records, start);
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
