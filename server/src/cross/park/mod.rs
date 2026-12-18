//! Wait admission, source settlement and the original Room departure.

mod arm;
pub mod deadline;
mod error;
pub use error::Error;
mod observation;
pub mod retirement;
mod schedule;

use core::{
    cell::UnsafeCell,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    basis::{
        nest::view::{VIEW_TURNS, ViewAdmission},
        pend::PreparedUse,
        room::{Occupancy, Room},
        sign::{DEADLINE_MEMBER, Sign, Tocks, WaitSetId},
        unit::Scope,
    },
    utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPin, TurnPlan, TurnWorkspace},
};

use crate::cross::holding::CAGE_HOLDING_TURNS;

use crate::cross::continuation::UnitPool;
pub use deadline::service_deadlines;
pub use deadline::{DeadlineError, DeadlineProgress};
pub(in crate::cross) use deadline::{program_deadlines, settle_deadlines};
use observation::{Link, LinkLocator, Pending, Prepared};
pub use observation::{QueueRegistrations, QueueSource, TickSource, WaitSource};
pub use retirement::{
    WaitProgress, service_wait_deadlines, service_waits, stop_wait, stop_wait_with_permit,
    withdraw_wait,
};
pub use schedule::{Schedule, schedule};

const SOURCES: usize = DEADLINE_MEMBER as usize;
// Per supplied source, with room for the four fixed Arm participants in the first row.
const ARM_TURNS_PER_SOURCE: usize = 4 + VIEW_TURNS + CAGE_HOLDING_TURNS;

struct Preparation<const M: usize> {
    busy: AtomicBool,
    storage: UnsafeCell<Scratch<M>>,
}

struct Scratch<const M: usize> {
    candidates: [Candidate; M],
    workspace: TurnWorkspace<'static, ARM_TURNS_PER_SOURCE, M>,
    pins: [[Option<TurnPin<'static>>; ARM_TURNS_PER_SOURCE]; M],
    len: usize,
}

/// The joint Turn consumes discovery before the source may publish. The
/// same prepaid workspace can then retain its exact rollback obligation.
#[derive(Default)]
enum Candidate {
    #[default]
    Vacant,
    Discovered(Pending, Option<ViewAdmission>),
    Reserved(Prepared, Option<PreparedUse>),
}

impl Candidate {
    fn pending(&self) -> &Pending {
        let Self::Discovered(source, _) = self else {
            unreachable!("discovered source")
        };
        source
    }

    fn grant(&self) -> Option<&PreparedUse> {
        let Self::Reserved(_, grant) = self else {
            unreachable!("reserved prefix")
        };
        grant.as_ref()
    }
}

struct Arm<'a, const M: usize> {
    preparation: &'a Preparation<M>,
}

// Each reservation exclusively owns the private workspace until joint Arm
// returns. Only its static lock references survive between reservations.
unsafe impl<const M: usize> Sync for Preparation<M> {}

impl<const M: usize> Preparation<M> {
    const fn new() -> Self {
        Self {
            busy: AtomicBool::new(false),
            storage: UnsafeCell::new(Scratch {
                candidates: [const { Candidate::Vacant }; M],
                workspace: TurnWorkspace::new(),
                pins: [const { [const { None }; ARM_TURNS_PER_SOURCE] }; M],
                len: 0,
            }),
        }
    }

    fn reserve(&self) -> Result<Arm<'_, M>, Error> {
        self.busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| Error::Busy)?;
        Ok(Arm { preparation: self })
    }
}

impl<const M: usize> Arm<'_, M> {
    fn storage(&mut self) -> &mut Scratch<M> {
        // Only the successful reservation has access until Drop.
        unsafe { &mut *self.preparation.storage.get() }
    }
}

impl<const M: usize> Drop for Arm<'_, M> {
    fn drop(&mut self) {
        let storage = self.storage();
        for candidate in &mut storage.candidates[..storage.len] {
            assert!(
                !matches!(candidate, Candidate::Reserved(..)),
                "settled preparation"
            );
            *candidate = Candidate::Vacant;
        }
        storage.len = 0;
        self.preparation.busy.store(false, Ordering::Release);
    }
}

// Discovery only. The Tock owns outstanding bits and the decision, and the
// source's table owns each original registration and its retained grant.
struct Roster<const M: usize> {
    links: [Option<Link>; M],
    len: usize,
    cursor: usize,
}

struct State<const C: usize, const M: usize> {
    tocks: Tocks<Occupancy, C>,
    scope: Option<Scope>,
    rosters: [Roster<M>; C],
}

impl<const C: usize, const M: usize> State<C, M> {
    fn check_scope(&self, scope: Scope) -> Result<(), Error> {
        if self.scope.is_some_and(|original| original != scope) {
            return Err(Error::Protection);
        }
        Ok(())
    }
}

/// Prepaid Tocks and source discovery routes for a resident kernel dispatcher.
/// `C` is the number of concurrent waits and `M` is the number of
/// supplied source positions per wait (the protocol limit is 32). One shared
/// preparation workspace is released before any Unit leaves the processor.
pub struct WaitSet<const C: usize, const M: usize> {
    state: TurnLock<State<C, M>>,
    preparation: Preparation<M>,
}

impl<const C: usize, const M: usize> WaitSet<C, M> {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(State {
                tocks: Tocks::new(),
                scope: None,
                rosters: [const {
                    Roster {
                        links: [const { None }; M],
                        len: 0,
                        cursor: 0,
                    }
                }; C],
            }),
            preparation: Preparation::new(),
        }
    }

    fn identity(&self) -> WaitSetId {
        WaitSetId(ptr::from_ref(self).addr())
    }

    /// Arm and deadline service must agree on both the Tock owner and clock.
    fn check_deadline_index<const D: usize>(
        &self,
        held: &mut TurnAccess<'_>,
        sign: &Sign<'_, D, Occupancy>,
    ) -> Result<(), Error> {
        let (state, deadlines) = held
            .access_pair(&self.state, &sign.deadlines)
            .expect("Tock and Sign");
        if !deadlines.accepts_owner(self.identity())
            || state
                .tocks
                .clock()
                .is_some_and(|owner| owner != sign.identity())
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn plan<'a, const D: usize>(
        &'a self,
        plan: &mut TurnPlan<'a, '_>,
        units: &'a UnitPool,
        room: &'a Room,
        sign: Option<&'a Sign<'_, D, Occupancy>>,
    ) {
        plan.insert(&self.state).expect("Tock owner");
        plan.insert(&units.state).expect("Unit owner");
        plan.insert(&room.state).expect("Room owner");
        if let Some(sign) = sign {
            plan.insert(&sign.deadlines).expect("deadline owner");
        }
    }

    fn with_turn<const D: usize, R>(
        &self,
        units: &UnitPool,
        room: &Room,
        sign: Option<&Sign<'_, D, Occupancy>>,
        operation: impl FnOnce(&mut TurnAccess<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        room.check_scope(units.scope)?;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan, units, room, sign);
        plan.acquire(TurnMode::Slow, |held| {
            held.access(&self.state)
                .expect("Tock owner")
                .check_scope(units.scope)?;
            operation(held)
        })?
    }
}

impl<const C: usize, const M: usize> Default for WaitSet<C, M> {
    fn default() -> Self {
        Self::new()
    }
}

impl From<crate::basis::sign::DeadlineFailure> for Error {
    fn from(error: crate::basis::sign::DeadlineFailure) -> Self {
        use crate::basis::sign::DeadlineFailure;
        match error {
            DeadlineFailure::Capacity => Self::Capacity,
            DeadlineFailure::IdentityExhausted => Self::IdentityExhausted,
            DeadlineFailure::Gone => Self::Gone,
            DeadlineFailure::NotDue | DeadlineFailure::AlreadyDue => Self::State,
        }
    }
}

impl From<crate::basis::sign::WaitError> for Error {
    fn from(error: crate::basis::sign::WaitError) -> Self {
        use crate::basis::sign::WaitError;
        match error {
            WaitError::Capacity => Self::Capacity,
            WaitError::IdentityExhausted => Self::IdentityExhausted,
            WaitError::Gone => Self::Gone,
            WaitError::State => Self::State,
        }
    }
}
