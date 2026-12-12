//! The one-way startup handoff to a resident, ordinarily scheduled Room.

use core::{mem::MaybeUninit, ops::Range};
use metal::model::PhysicalRange;

use super::{Retirement, startup::Startup};

use {
    crate::{
        basis::{
            pend::HoldingAccess,
            room::{AdmissionId, Admissions, Occupancy, Participants, Room},
            unit::{Scope, Stacks, UnitId, UnitPermit, UnitRecord},
        },
        cross::{
            continuation::{KernelBinding, UnitPool},
            custody::internal::Binding,
            participation::{
                self,
                establishment::{EstablishError, EstablishFailure, establish_in},
            },
        },
        units::request::{FirstUser, StartupRoute},
    },
    metal::processor::treaty::{
        self, DispatchSet, Dispatchers, Major, ProcessorId, RuntimeEntry, Terminal,
    },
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

pub struct FirstUnits {
    pub kernel: (UnitId, AdmissionId),
    pub user: UnitId,
    pub submit: HoldingAccess<UnitPermit>,
    pub position: &'static crate::basis::unit::FirstAdmission,
}

/// Inputs retained by their ordinary runtime owners across the switch.
pub struct Launch {
    pub units: &'static UnitPool,
    pub room: &'static Room,
    pub dispatchers: &'static DispatchSet<Occupancy>,
    pub binding: Binding,
    pub first: FirstUnits,
    pub service: &'static StartupRoute,
    pub terminal: Terminal,
}

pub struct Runtime {
    startup: Startup,
    terminal: Terminal,
    major: ProcessorId,
    early_stack: Range<usize>,
    early_physical_stack: PhysicalRange,
    enter: fn(&'static Self, FirstUser) -> !,
}

pub struct PrepareFailure {
    pub seal: Seal,
    pub storage: &'static mut MaybeUninit<RuntimeEntry<Runtime>>,
    pub reason: participation::Error,
}

pub struct Prepared(&'static RuntimeEntry<Runtime>);

impl Seal {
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
    pub fn establish<const A: usize, const P: usize, const S: usize>(
        &mut self,
        major: Major,
        binding: Binding,
        stacks: &'static mut Stacks<S>,
        records: &'static mut [UnitRecord<KernelBinding>],
        admissions: &'static mut Admissions<A>,
        participants: &'static mut Participants<P>,
        dispatchers: &'static mut Dispatchers<Occupancy, P>,
    ) -> Result<(UnitPool, Room, DispatchSet<Occupancy>), EstablishFailure<A, P, S>> {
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

    /// Move the original qualification into permanent launch storage. A
    /// refused preparation preserves the qualification and the Room gate.
    pub fn prepare(
        self,
        launch: Launch,
        entry: fn(&'static Runtime, FirstUser) -> !,
        storage: &'static mut MaybeUninit<RuntimeEntry<Runtime>>,
    ) -> Result<Prepared, PrepareFailure> {
        if self.scope != Some(launch.units.scope) {
            return Err(PrepareFailure {
                seal: self,
                storage,
                reason: participation::Error::Protection,
            });
        }
        let startup = Startup {
            units: launch.units,
            room: launch.room,
            dispatchers: launch.dispatchers,
            binding: launch.binding,
            kernel: launch.first.kernel,
            user: launch.first.user,
            submit: launch.first.submit,
            position: launch.first.position,
            service: launch.service,
        };
        if let Err(reason) = startup.prepare(self.major) {
            return Err(PrepareFailure {
                seal: self,
                storage,
                reason,
            });
        }
        Ok(Prepared(storage.write(RuntimeEntry::new(
            Runtime::arrive,
            Runtime {
                startup,
                terminal: launch.terminal,
                major: self.major,
                early_stack: self.early_stack,
                early_physical_stack: self.early_physical_stack,
                enter: entry,
            },
        ))))
    }
}

impl Prepared {
    /// Restart a peer on its own original Minor before the major seals Boot.
    /// The Room remains closed until the major arrives on its own Minor.
    ///
    /// # Safety
    /// As for DispatchSet::run, settle every live obligation on the startup
    /// frames. The continuation must wait for the actual Seal before Attach.
    pub unsafe fn enter_minor<T>(
        &self,
        entry: &'static RuntimeEntry<T>,
    ) -> Result<!, metal::processor::treaty::DispatchError> {
        let runtime = self.0.input();
        if treaty::try_current_processor() == Some(runtime.major) {
            return Err(treaty::DispatchError::Context);
        }
        unsafe { runtime.startup.dispatchers.run(entry) }
    }

    /// Switch to the actual resident dispatcher. Failure before the machine
    /// switch leaves the same prepared launch and does not open the Room.
    ///
    /// # Safety
    /// All retained input and recovery relationships must have durable owners.
    /// The trusted image must keep the native context and dispatcher stack
    /// mapped, with no live borrows or obligations on the abandoned stack.
    /// Retain the Major, its claim and the terminal prefix at identical
    /// addresses in every runtime root, with all old returns excluded.
    pub unsafe fn enter(&self) -> Result<!, participation::Error> {
        let runtime = self.0.input();
        runtime.startup.prepare(runtime.major)?;
        unsafe {
            participation::run_in(runtime.startup.dispatchers, runtime.startup.binding, self.0)
        }
    }
}

impl Runtime {
    fn arrive(&'static self) -> ! {
        let check = || {
            let stack = self.startup.dispatchers.resident_stack_range()?;
            if self.early_stack.start < stack.end && stack.start < self.early_stack.end {
                return Err(participation::Error::Protection);
            }
            // Prepared::enter transferred all old frame obligations.
            // The original Major becomes terminal storage before Attach.
            if treaty::try_current_processor() != Some(self.major)
                || !unsafe { treaty::arm_secondary(self.early_stack.clone()) }
            {
                return Err(participation::Error::Protection);
            }
            self.startup.seal(self.major)
        };
        if let Err(error) = check() {
            self.terminal.reject(format_args!("Boot Seal: {error:?}"));
        }
        (self.enter)(self, self.first_user())
    }

    /// Account for switching off the original major stack. The retirement
    /// owner still supplies applicable reader, translator and device evidence.
    pub fn record_stack_departure(&self, retirement: &mut Retirement) -> bool {
        retirement.record_stack_departure(self.early_physical_stack)
    }

    /// Hand the confirmed first service dependency to the K entry.
    fn first_user(&self) -> FirstUser {
        FirstUser {
            user: self.startup.user,
            kernel: self.startup.kernel,
            submit: self.startup.submit,
            position: self.startup.position,
            service: self.startup.service,
        }
    }

    pub fn room(&self) -> &'static Room {
        self.startup.room
    }

    pub fn dispatchers(&self) -> &'static DispatchSet<Occupancy> {
        self.startup.dispatchers
    }

    pub fn units(&self) -> &'static UnitPool {
        self.startup.units
    }

    pub fn binding(&self) -> Binding {
        self.startup.binding
    }

    pub fn terminal(&self) -> Terminal {
        self.terminal
    }
}
