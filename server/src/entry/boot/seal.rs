//! The one-way startup handoff to a resident, ordinarily scheduled Room.

use core::ops::Range;
use metal::model::PhysicalRange;

use super::{Retirement, startup::Startup};

use {
    crate::{
        basis::{
            room::{Admissions, Occupancy, Participants, Room},
            unit::{Scope, Stacks, UnitRecord},
        },
        cross::{
            continuation::{KernelBinding, UnitPool},
            custody::internal::Binding,
            participation::{
                self,
                establishment::{EstablishError, EstablishFailure, establish_in},
            },
        },
    },
    metal::processor::treaty::{self, DispatchSet, Dispatchers, Major, ProcessorId},
};

/// The founding authority remaining after the original inputs and first
/// qualifications have been transferred.
#[must_use]
pub struct Seal {
    major: ProcessorId,
    early_stack: Range<usize>,
    early_physical_stack: PhysicalRange,
    scope: Option<Scope>,
}

/// Physical evidence scoped to the original Major stack alone.
pub struct Departure(pub(super) PhysicalRange);
impl Departure {
    pub fn record_stack_departure(&self, retirement: &mut Retirement) -> bool {
        retirement.record_stack_departure(self.0)
    }
}

impl Seal {
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub(super) fn from_boot(
        major: ProcessorId,
        early_stack: Range<usize>,
        early_physical_stack: PhysicalRange,
    ) -> Self {
        Self {
            major,
            early_stack,
            early_physical_stack,
            scope: None,
        }
    }

    /// Establish the first Room without admitting any processor to it.
    /// The normal founding and Submit paths can already leave K Ready.
    pub fn establish<const A: usize, const P: usize, const S: usize, const D: usize>(
        &mut self,
        major: Major,
        binding: Binding,
        stacks: &'static mut Stacks<S>,
        records: &'static mut [UnitRecord<KernelBinding>],
        admissions: &'static mut Admissions<A>,
        participants: &'static mut Participants<P>,
        dispatchers: &'static mut Dispatchers<Occupancy, D>,
    ) -> Result<(UnitPool, Room, DispatchSet<Occupancy>), EstablishFailure<A, P, S, D>> {
        if self.early_stack.len() != treaty::stack::MAJOR
            || self.scope.is_some()
            || treaty::try_current_processor() != Some(self.major)
            || !dispatchers.prepare_runtime(self.major)
        {
            return Err(EstablishFailure {
                major,
                stacks,
                records,
                admissions,
                participants,
                dispatchers,
                reason: EstablishError::WrongHandoff,
            });
        }
        let (units, mut room, set) = establish_in(
            major,
            binding,
            stacks,
            records,
            admissions,
            participants,
            dispatchers,
        )?;
        room.defer_attachment(self.major);
        self.scope = Some(units.scope);
        Ok((units, room, set))
    }

    pub(super) fn check(&self, startup: Startup) -> Result<(), participation::Error> {
        if self.scope != Some(startup.units.scope) {
            return Err(participation::Error::Protection);
        }
        startup.prepare(self.major)
    }

    pub(super) fn commit(&self, startup: Startup) -> Result<Departure, participation::Error> {
        let stack = startup.dispatchers.resident_stack_range()?;
        if (self.early_stack.start < stack.end && stack.start < self.early_stack.end)
            || treaty::try_current_processor() != Some(self.major)
            || self.scope != Some(startup.units.scope)
        {
            return Err(participation::Error::Protection);
        }
        // The dispatcher has abandoned the original Major frames. Keep the
        // same backing as the terminal prefix before opening the Room.
        if !unsafe { treaty::arm_secondary(self.early_stack.clone()) } {
            return Err(participation::Error::Protection);
        }
        startup.seal(self.major)?;
        Ok(Departure(self.early_physical_stack))
    }
}
