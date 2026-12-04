//! Resident supplies composed by native test images.

use limen_server::{
    basis::{
        room::{Admissions, Occupancy, Participants, Room},
        unit::{KernelProfile, Stacks, UnitRecord},
    },
    cross::execution::{EstablishFailure, KernelBinding, UnitPool, establish_with_stacks},
    metal::processor::treaty::{DispatchSet, Dispatchers, Major, Terminal},
};

pub struct Resident {
    pub units: UnitPool,
    pub room: Room,
    pub dispatchers: DispatchSet<Occupancy>,
    pub terminal: Terminal,
}

impl Resident {
    pub fn new<const A: usize, const P: usize, const S: usize>(
        major: Major,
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
