//! Resident supplies composed by native test images.

use {
    limen_server::{
        basis::{
            room::{Admissions, Occupancy, Participants, Room},
            unit::{KernelProfile, Stacks, UnitRecord},
        },
        cross::{
            continuation::{KernelBinding, UnitPool},
            participation::establishment::{EstablishFailure, establish_with_stacks},
        },
    },
    metal::processor::treaty::{DispatchSet, Dispatchers, InitialEntry, Terminal},
};

pub struct Resident {
    pub units: UnitPool,
    pub room: Room,
    pub dispatchers: DispatchSet<Occupancy>,
    pub terminal: Terminal,
}

impl Resident {
    pub fn new<const A: usize, const P: usize, const S: usize>(
        major: InitialEntry,
        terminal: Terminal,
        profile: KernelProfile,
        stacks: &'static mut Stacks<S>,
        records: &'static mut [UnitRecord<KernelBinding>],
        admissions: &'static mut Admissions<A>,
        participants: &'static mut Participants<P>,
        dispatchers: &'static mut Dispatchers<Occupancy, P>,
    ) -> Result<Self, EstablishFailure<A, P, S>> {
        let (units, room, dispatchers) = establish_with_stacks(
            major,
            profile,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
        )?;
        Ok(Self {
            units,
            room,
            dispatchers,
            terminal,
        })
    }
}

/// Original Cage and prepaid Unit return position supplied by a native test.
pub struct UnitHome {
    cage: limen_server::basis::cage::CageStorage,
    object: limen_server::basis::cage::ObjectSlot<limen_server::basis::unit::UnitCustody>,
}

impl UnitHome {
    pub const fn new() -> Self {
        Self {
            cage: limen_server::basis::cage::CageStorage::new(),
            object: limen_server::basis::cage::ObjectSlot::new(),
        }
    }

    pub fn publish(
        &'static self,
        pool: &UnitPool,
        unit: limen_server::basis::unit::UnitId,
    ) -> (
        limen_server::basis::cage::CageOwner,
        limen_server::basis::unit::PublishedUnit,
    ) {
        let home = self.cage.create().unwrap();
        let object = pool
            .publish_in(
                unit,
                home.directory(),
                &self.object,
                limen_server::utils::sync::treaty::TurnMode::Slow,
            )
            .unwrap();
        (home, object)
    }
}
