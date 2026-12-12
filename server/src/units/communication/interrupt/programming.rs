//! A single native destination, bounded original programming receipts and
//! recovery through the retained controller route. No MMIO under a Turn.
use super::{BindingId, Error, InterruptSource, Link, PhysicalAddress, State, delivery::Delivery};
use crate::{
    basis::pend::{CHAIN_TURNS, HOLDING_PINS, role::RolePermit},
    cross::holding::{CAGE_AUTHORITY_TURNS, HoldingSource, SourceError},
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};
use metal::interrupt::treaty::{RouteControl, RouteOperation, RouteState};

const ROUNDS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProgrammingId {
    pub(super) binding: BindingId,
    pub(super) round: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Progress {
    Recorded = 1,
    Issuing = 2,
    Awaiting = 3,
    Completed = 4,
    Cancelled = 5,
    /// Reserved for controllers proving supersession of an uncertain write.
    Isolated = 6,
}

#[derive(Clone, Copy)]
pub(super) struct History {
    pub(super) binding: BindingId,
    pub(super) rows: [Option<Progress>; ROUNDS],
}

/// The original controller context survives uncertain retirement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Association {
    Software,
    Ready(u64),
    Occupied(u64),
    Retiring(u64),
    Isolated(u64),
}

pub(super) enum Retirement {
    Unprogrammed,
    Native,
}

enum Drive {
    Finished(Progress),
    Start,
    Retry,
}

impl Progress {
    fn issue(&mut self) -> Drive {
        let action = match *self {
            Self::Recorded => Drive::Start,
            Self::Issuing | Self::Awaiting => Drive::Retry,
            Self::Completed | Self::Cancelled | Self::Isolated => return Drive::Finished(*self),
        };
        *self = Self::Issuing;
        action
    }

    fn acknowledge(&mut self, confirmed: bool) -> Result<Self, Error> {
        if *self != Self::Issuing {
            return Err(Error::Stale);
        }
        *self = if confirmed {
            Self::Completed
        } else {
            Self::Awaiting
        };
        Ok(*self)
    }

    fn cancel_unissued(&mut self) {
        if *self == Self::Recorded {
            *self = Self::Cancelled;
        }
    }
}

pub(super) struct Hardware {
    association: Association,
    pub(super) rows: [Option<Progress>; ROUNDS],
    count: usize,
    pub(super) delivery: Delivery,
}

impl Hardware {
    pub(super) const EMPTY: Self = Self {
        association: Association::Software,
        rows: [None; ROUNDS],
        count: 0,
        delivery: Delivery::EMPTY,
    };

    pub(super) fn context(&self) -> Option<u64> {
        match self.association {
            Association::Software => None,
            Association::Ready(c)
            | Association::Occupied(c)
            | Association::Retiring(c)
            | Association::Isolated(c) => Some(c),
        }
    }

    pub(super) fn can_retire(&self, retirement: Retirement) -> bool {
        self.delivery.drained()
            && matches!(
                (retirement, self.association),
                (Retirement::Unprogrammed, Association::Software)
                    | (Retirement::Native, Association::Isolated(_))
            )
    }

    fn isolated(&self) -> bool {
        matches!(self.association, Association::Isolated(_))
    }

    fn attach(&mut self, context: u64) -> Result<(), Error> {
        if self.association != Association::Software {
            return Err(Error::Occupied);
        }
        self.association = Association::Ready(context);
        Ok(())
    }

    pub(super) fn completed(&self) -> bool {
        self.count != 0 && self.rows[self.count - 1] == Some(Progress::Completed)
    }

    pub(super) fn record(
        &mut self,
        binding: BindingId,
        round: u64,
    ) -> Result<ProgrammingId, Error> {
        let Association::Ready(context) = self.association else {
            return Err(Error::Pending);
        };
        if round != self.count as u64 {
            return Err(Error::Pending);
        }
        let pos = self.count;
        let row = self.rows.get_mut(pos).ok_or(Error::Exhausted)?;
        *row = Some(Progress::Recorded);
        self.count += 1;
        self.association = Association::Occupied(context);
        Ok(ProgrammingId {
            binding,
            round: pos,
        })
    }

    pub(super) fn close(&mut self) {
        if let Association::Ready(context) = self.association {
            self.association = Association::Occupied(context);
        }
        if let Some(Some(latest)) = self.rows[..self.count].last_mut() {
            latest.cancel_unissued();
        }
        self.delivery.cancel();
    }

    fn clear(
        &mut self,
        round: usize,
        source: (PhysicalAddress, u32),
        destination: Option<(PhysicalAddress, u64, u32)>,
    ) -> Result<(), Error> {
        if round + 1 != self.count || !self.completed() || !self.delivery.drained() {
            return Err(Error::Stale);
        }
        let (Association::Occupied(context) | Association::Ready(context)) = self.association
        else {
            return Err(Error::WrongSource);
        };
        if destination != Some((source.0, context, source.1)) {
            return Err(Error::WrongSource);
        }
        self.association = Association::Ready(context);
        Ok(())
    }

    fn begin_isolation(
        &mut self,
        source: (PhysicalAddress, u32),
        destination: Option<(PhysicalAddress, u64, u32)>,
        status: RouteState,
    ) -> Result<(), Error> {
        let context = self.context().ok_or(Error::WrongSource)?;
        if !(matches!(
            self.association,
            Association::Retiring(_) | Association::Isolated(_)
        ) && status == RouteState::Retired)
            && destination != Some((source.0, context, source.1))
        {
            return Err(Error::WrongSource);
        }
        if !self.delivery.drained()
            || self.rows.contains(&Some(Progress::Issuing))
            || self.rows.contains(&Some(Progress::Awaiting))
        {
            return Err(Error::Pending);
        }
        if !self.isolated() {
            self.association = Association::Retiring(context);
        }
        Ok(())
    }

    fn finish_isolation(&mut self) -> Result<(), Error> {
        match self.association {
            Association::Retiring(context) => self.association = Association::Isolated(context),
            Association::Isolated(_) => (),
            _ => return Err(Error::Stale),
        }
        Ok(())
    }

    fn row(&mut self, id: ProgrammingId) -> Result<&mut Progress, Error> {
        self.rows
            .get_mut(id.round)
            .and_then(Option::as_mut)
            .ok_or(Error::Stale)
    }
}

impl<const N: usize> InterruptSource<N> {
    /// The owner retains the same prepared route and exclusive receiver until isolation.
    pub fn attach(&self, id: BindingId, route: &impl RouteControl) -> Result<(), Error> {
        let (controller, context, source) = route.destination().ok_or(Error::WrongSource)?;
        if (controller, source) != self.source() || route.state() != RouteState::Prepared {
            return Err(Error::WrongSource);
        }
        self.state.acquire(|state| {
            let State::Registered(b, Link::Bound(_)) = state else {
                return Err(Error::Shutting);
            };
            if b.id() != id {
                return Err(Error::Stale);
            }
            b.hardware.attach(context)
        })?
    }

    pub fn rearm<'a>(
        &'static self,
        control: impl Into<HoldingSource<'a, RolePermit>>,
        id: BindingId,
        round: u64,
        mode: TurnMode,
    ) -> Result<ProgrammingId, Error> {
        let control = control.into().discover()?;
        let (keys, sender) = self.live(id)?;
        let mut work = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 2 * CHAIN_TURNS + 4 }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.control.plan_role(&mut plan);
        control.plan_authority(&mut plan)?;
        self.plan_live(&mut plan, keys, sender)?;
        plan.acquire(mode, |held| {
            let holding = control.holding(held)?;
            self.control
                .role_held(held, holding, Self::class())
                .map_err(SourceError::from)?;
            self.check_live(held, id, keys)?;
            held.access(&self.state)
                .expect("IRQ record")
                .original(id)?
                .hardware
                .record(id, round)
        })?
    }

    // Current and retired generations share one exact observation rule.
    fn progress_held(
        &self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        id: ProgrammingId,
    ) -> Result<Progress, Error> {
        let state = held.access(&self.state).expect("IRQ record");
        if let Ok(b) = state.original(id.binding) {
            return b.hardware.row(id).copied();
        }
        held.access(&self.history)
            .expect("history")
            .as_ref()
            .filter(|h| h.binding == id.binding)
            .and_then(|h| h.rows.get(id.round))
            .copied()
            .flatten()
            .ok_or(Error::Stale)
    }

    pub(super) fn observe_held(
        &self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        binding: BindingId,
        round: Option<usize>,
    ) -> Result<u64, Error> {
        if let Some(round) = round {
            return self
                .progress_held(held, ProgrammingId { binding, round })
                .map(|p| p as u64);
        }
        match held.access(&self.state).expect("IRQ record").phase(binding) {
            Ok(super::Phase::Bound) => Ok(1),
            Ok(super::Phase::Shutting) => Ok(2),
            Err(_)
                if held
                    .access(&self.history)
                    .expect("history")
                    .as_ref()
                    .is_some_and(|h| h.binding == binding) =>
            {
                Ok(3)
            }
            Err(error) => Err(error),
        }
    }

    pub fn inspect_programming(&self, id: ProgrammingId) -> Result<Progress, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("IRQ record");
        plan.insert(&self.history).expect("retired generation");
        plan.acquire(TurnMode::Fast, |held| self.progress_held(held, id))?
    }

    /// Advance a recorded operation or recover a lost return. A controller
    /// error leaves the same operation pending, never a fresh programming ID.
    ///
    /// # Safety
    /// The exclusive native owner has installed all receiving contexts and
    /// retained their claim storage. Any previous issuer has stopped. The
    /// route is the original exclusive lease supplied to attach.
    pub unsafe fn drive(
        &self,
        id: ProgrammingId,
        route: &mut impl RouteControl,
    ) -> Result<Progress, Error> {
        let (controller, context, number) = route.destination().ok_or(Error::WrongSource)?;
        if (controller, number) != self.source() {
            return Err(Error::WrongSource);
        }
        let action = self.state.acquire(|state| {
            let hw = &mut state.original(id.binding)?.hardware;
            if !matches!(hw.association, Association::Occupied(c) | Association::Ready(c) if c == context) {
                return Err(Error::WrongSource);
            }
            Ok(hw.row(id)?.issue())
        })??;
        if let Drive::Finished(progress) = action {
            return Ok(progress);
        }
        let result = match (id.round, route.state()) {
            (0, RouteState::Prepared | RouteState::Unconfirmed(RouteOperation::Publish)) => unsafe {
                route.publish()
            },
            (1.., RouteState::Masked | RouteState::Unconfirmed(RouteOperation::Resume)) => unsafe {
                route.resume()
            },
            (_, RouteState::Open) if matches!(action, Drive::Retry) => Ok(()),
            _ => return Err(Error::Pending),
        };
        let confirmed = result.is_ok() && route.state() == RouteState::Open;
        self.state.acquire(|state| {
            state
                .original(id.binding)?
                .hardware
                .row(id)?
                .acknowledge(confirmed)
        })?
    }

    /// # Safety
    /// The original owner has cleared the device cause for this service
    /// round, masked the retained route and drained the original claim.
    pub unsafe fn cleared(
        &self,
        id: ProgrammingId,
        route: &impl RouteControl,
    ) -> Result<(), Error> {
        let destination = route.destination();
        if route.state() != RouteState::Masked {
            return Err(Error::Pending);
        }
        self.state.acquire(|state| {
            let State::Registered(b, Link::Bound(_)) = state else {
                return Err(Error::Shutting);
            };
            if b.id() != id.binding {
                return Err(Error::Stale);
            }
            let hw = &mut b.hardware;
            hw.clear(id.round, self.source(), destination)
        })?
    }

    /// Seal association before physical retirement. A failed native return
    /// keeps the original generation sealed for another observation.
    ///
    /// # Safety
    /// The controller owner has excluded reception, stopped device assertion,
    /// drained the gateway and all unassociated claims, and stopped issuers.
    /// The route is the original retained lease, including on a retry.
    pub unsafe fn isolate(
        &self,
        id: BindingId,
        route: &mut impl RouteControl<Retired = ()>,
    ) -> Result<(), Error> {
        let destination = route.destination();
        let status = route.state();
        self.state.acquire(|state| {
            let State::Registered(b, Link::Shutting) = state else {
                return Err(Error::Pending);
            };
            if b.id() != id {
                return Err(Error::Stale);
            }
            let hw = &mut b.hardware;
            hw.begin_isolation(self.source(), destination, status)
        })??;
        if status != RouteState::Retired {
            unsafe { route.retire() }.map_err(|_| Error::Pending)?;
        }
        if route.state() != RouteState::Retired {
            return Err(Error::Pending);
        }
        self.state.acquire(|state| {
            let hw = &mut state.original(id)?.hardware;
            hw.finish_isolation()
        })?
    }
}
