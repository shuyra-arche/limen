//! Original participant custody, byte-effect claim and exact recovery.

use core::{
    array, mem,
    sync::atomic::{
        AtomicU8,
        Ordering::{Acquire, Relaxed, Release},
    },
};

use super::super::{Error, Flat, HeldAt, holding::reference::HoldingRef};
use super::{MaintenanceCopy, MaintenanceZero, ObservedSlice};
use crate::{
    basis::{
        cell::{
            self, AccessId, CellRef, MaintenanceId, Rights,
            maintenance::access::{self, AcceptedAccess, AccessSpec, PreparedAccess, ReceiverId},
        },
        pend::{self, Registration},
    },
    metal::{
        memory::access::treaty::ram::RetainedBytes,
        sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

impl HoldingRef {
    fn check_receiver(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellRef,
        expected: Option<MaintenanceReceiver>,
    ) -> Result<(), Error> {
        self.candidate(cell).cell(held)?;
        let binding = self.locked(held)?.maintenance.ok_or(Error::Scope)?;
        if binding.receiver != expected {
            return Err(if expected.is_none() {
                Error::Conflict
            } else {
                Error::Scope
            });
        }
        Ok(())
    }

    fn attach_receiver(self, held: &mut TurnAccess<'_>, receiver: MaintenanceReceiver) {
        self.locked(held)
            .expect("preflighted Holding")
            .maintenance
            .as_mut()
            .expect("preflighted maintenance")
            .attach(receiver);
    }

    fn detach_receiver(self, held: &mut TurnAccess<'_>, receiver: MaintenanceReceiver) {
        self.locked(held)
            .expect("preflighted Holding")
            .maintenance
            .as_mut()
            .expect("preflighted maintenance")
            .detach(receiver);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Side {
    holding: HoldingRef,
    physical: AccessSpec,
}

impl Side {
    pub(super) fn new(flat: &Flat, slice: ObservedSlice) -> Self {
        Self {
            holding: HoldingRef::new(flat, slice.held),
            physical: slice.physical(),
        }
    }

    fn slice(self) -> ObservedSlice {
        ObservedSlice {
            held: self.holding.at,
            round: self.physical.round,
            after: self.physical.after,
            control: self.physical.control,
            authority: self.physical.authority,
            range: self.physical.range,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenanceOutcome {
    Cancelled,
    Completed,
}

impl MaintenanceOutcome {
    fn settlement(cancel: bool) -> Self {
        if cancel {
            Self::Cancelled
        } else {
            Self::Completed
        }
    }
}

/// The actual Flat receiver and its original recovery entry.
#[derive(Clone, Copy)]
pub enum MaintenanceReceiver {
    Zero(&'static MaintenanceZero),
    Copy(&'static MaintenanceCopy),
}

impl MaintenanceReceiver {
    // Cell compares this stable nonzero receiver address with its original round
    // and AccessId. Recovery takes the actual reference from the checked Holding.
    pub(in crate::basis::flat) fn id(self) -> ReceiverId {
        match self {
            Self::Zero(receiver) => ReceiverId::of(receiver),
            Self::Copy(receiver) => ReceiverId::of(receiver),
        }
    }

    /// Advance an exact shared physical Use through its actual receiver.
    /// A revoke does not discard an accepted operation or its material.
    ///
    /// # Safety
    /// Preserve the original coherent RAM and exclusion contract of advance().
    pub unsafe fn advance_revocation(
        self,
        sweep: &pend::Sweep,
        mode: TurnMode,
    ) -> Result<bool, Error> {
        match sweep.discover(mode)? {
            pend::Discovery::Settled => Ok(true),
            pend::Discovery::Progress | pend::Discovery::Scanned => Ok(false),
            pend::Discovery::Use(edge) => {
                let access = match self {
                    Self::Zero(receiver) => receiver.0.access_for_registration(edge)?,
                    Self::Copy(receiver) => receiver.0.access_for_registration(edge)?,
                };
                if let Some(access) = access {
                    unsafe { self.advance(access, mode) }?;
                } else {
                    let mut workspace = TurnWorkspace::<1>::new();
                    let mut plan = workspace.plan();
                    edge.plan_branch(&mut plan);
                    if plan.acquire(mode, |held| edge.check_handoff(held))?? {
                        return Err(Error::Scope);
                    }
                }
                Ok(false)
            }
        }
    }

    /// Cancel an original preparation or finish an already completed effect.
    /// An accepted effect still waiting or executing retains its material.
    pub fn recover(self, access: AccessId, mode: TurnMode) -> Result<MaintenanceOutcome, Error> {
        match self {
            Self::Zero(receiver) => receiver.0.recover(access, self, mode),
            Self::Copy(receiver) => receiver.0.recover(access, self, mode),
        }
    }

    /// Advance the original operation from either of its registered sides.
    ///
    /// # Safety
    /// The caller preserves the originally admitted coherent RAM mapping
    /// and exclusion for the entire effect. This may perform the accepted
    /// byte operation if no other executor has started it.
    pub unsafe fn advance(
        self,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MaintenanceOutcome, Error> {
        match self.recover(access, mode) {
            Err(Error::Acquire(TurnAcquireError::Busy)) => {}
            result => return result,
        }
        match self {
            Self::Zero(receiver) => unsafe { receiver.clear(access)? },
            Self::Copy(receiver) => {
                let pair = receiver.original_pair(access)?;
                unsafe { receiver.copy(pair)? };
            }
        }
        self.recover(access, mode)
    }
}

impl PartialEq for MaintenanceReceiver {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for MaintenanceReceiver {}

struct Work<T, const N: usize> {
    holdings: [HoldingRef; N],
    accesses: [T; N],
}

#[derive(Clone, Copy)]
pub(super) struct History {
    pub(super) held: HeldAt,
    pub(super) round: MaintenanceId,
    access: AccessId,
}

#[derive(Clone, Copy)]
struct Receipt<const N: usize> {
    sides: [History; N],
    outcome: MaintenanceOutcome,
}

enum Position<const N: usize> {
    Empty,
    Prepared(Work<PreparedAccess, N>),
    Accepted(Work<AcceptedAccess, N>),
    Settled(Receipt<N>),
}

impl<const N: usize> Position<N> {
    fn active(&self) -> Option<([Side; N], [AccessId; N])> {
        match self {
            Self::Prepared(work) => Some((
                array::from_fn(|index| Side {
                    holding: work.holdings[index],
                    physical: work.accesses[index].spec(),
                }),
                work.accesses.each_ref().map(PreparedAccess::id),
            )),
            Self::Accepted(work) => Some((
                array::from_fn(|index| Side {
                    holding: work.holdings[index],
                    physical: work.accesses[index].spec(),
                }),
                work.accesses.each_ref().map(AcceptedAccess::id),
            )),
            _ => None,
        }
    }

    // Settlement does not retain the full admission specifications or
    // physical authority snapshots on the path that returns material.
    fn settlement(&self) -> Option<([HoldingRef; N], [History; N])> {
        match self {
            Self::Prepared(work) => Some((
                work.holdings,
                array::from_fn(|index| History {
                    held: work.holdings[index].at,
                    round: work.accesses[index].round(),
                    access: work.accesses[index].id(),
                }),
            )),
            Self::Accepted(work) => Some((
                work.holdings,
                array::from_fn(|index| History {
                    held: work.holdings[index].at,
                    round: work.accesses[index].round(),
                    access: work.accesses[index].id(),
                }),
            )),
            _ => None,
        }
    }

    fn registrations(&self) -> [Option<Registration>; N] {
        match self {
            Self::Accepted(work) => work
                .accesses
                .each_ref()
                .map(|access| Some(access.registration())),
            _ => [None; N],
        }
    }

    fn receipt(&self, accesses: [AccessId; N]) -> Option<Receipt<N>> {
        match self {
            Self::Settled(receipt) if receipt.sides.map(|side| side.access) == accesses => {
                Some(*receipt)
            }
            _ => None,
        }
    }
}

const READY: u8 = 0;
const EXECUTING: u8 = 1;
const COMPLETED: u8 = 2;

/// The ordinary ownership transition and independent physical execution word.
pub(super) struct Operation<const N: usize> {
    position: TurnLock<Position<N>>,
    effect: AtomicU8,
}

impl<const N: usize> Operation<N> {
    pub(super) const fn new() -> Self {
        Self {
            position: TurnLock::new(Position::Empty),
            effect: AtomicU8::new(READY),
        }
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.position)
            .expect("original maintenance receiver");
    }

    fn position<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut Position<N> {
        held.access(&self.position)
            .expect("original maintenance receiver")
    }

    pub(super) fn prepare<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        sides: [Side; N],
        cells: [CellRef; N],
        rights: [Rights; N],
        receiver: MaintenanceReceiver,
    ) -> Result<[AccessId; N], Error> {
        if !matches!(self.position(held), Position::Empty) {
            return Err(Error::Conflict);
        }
        access::check_distinct(&cells)?;
        let mut plans = [const { None }; N];
        for (index, (side, cell)) in sides.into_iter().zip(cells).enumerate() {
            side.holding.check_receiver(held, cell, None)?;
            plans[index] =
                Some(cell.plan_access(held, side.physical, rights[index], receiver.id())?);
        }
        let mut plans = plans.into_iter();
        let accesses = array::from_fn::<_, N, _>(|index| {
            let access = cells[index]
                .publish_access(held, plans.next().flatten().expect("preflighted Cell"));
            sides[index].holding.attach_receiver(held, receiver);
            access
        });
        let ids = accesses.each_ref().map(PreparedAccess::id);
        self.effect.store(READY, Relaxed);
        *self.position(held) = Position::Prepared(Work {
            holdings: sides.map(|side| side.holding),
            accesses,
        });
        Ok(ids)
    }

    pub(super) fn observe(&self) -> Result<Option<[AccessId; N]>, Error> {
        Ok(self
            .position
            .acquire(|position| position.active().map(|(_, accesses)| accesses))?)
    }

    pub(super) fn original_operation(&self, access: AccessId) -> Result<[AccessId; N], Error> {
        self.position.acquire(|position| {
            let ids = match position {
                Position::Settled(receipt) => receipt.sides.map(|side| side.access),
                _ => position.active().ok_or(Error::Gone)?.1,
            };
            ids.contains(&access).then_some(ids).ok_or(Error::Scope)
        })?
    }

    pub(super) fn slices(&self, accesses: [AccessId; N]) -> Result<[ObservedSlice; N], Error> {
        self.position.acquire(|position| {
            let (sides, ids) = position.active().ok_or(Error::Gone)?;
            if ids != accesses {
                return Err(Error::Scope);
            }
            Ok(sides.map(Side::slice))
        })?
    }

    pub(super) fn registrations(
        &self,
        accesses: [AccessId; N],
    ) -> Result<[Option<Registration>; N], Error> {
        self.position.acquire(|position| {
            let (_, ids) = position.active().ok_or(Error::Gone)?;
            if ids != accesses {
                return Err(Error::Scope);
            }
            Ok(position.registrations())
        })?
    }

    fn access_for_registration(&self, original: Registration) -> Result<Option<AccessId>, Error> {
        Ok(self.position.acquire(|position| match position {
            Position::Accepted(work) => work
                .accesses
                .iter()
                .find(|access| access.registration() == original)
                .map(AcceptedAccess::id),
            _ => None,
        })?)
    }

    pub(super) fn receipt(
        &self,
        accesses: [AccessId; N],
    ) -> Result<Option<MaintenanceOutcome>, Error> {
        Ok(self
            .position
            .acquire(|position| position.receipt(accesses).map(|receipt| receipt.outcome))?)
    }

    pub(super) fn acknowledge(&self, accesses: [AccessId; N]) -> Result<(), Error> {
        self.position.acquire(|position| {
            position.receipt(accesses).ok_or(Error::Scope)?;
            *position = Position::Empty;
            Ok(())
        })?
    }

    pub(super) fn replay(
        &self,
        accesses: [AccessId; N],
        cancel: bool,
        matches: impl FnOnce([History; N]) -> bool,
    ) -> Result<bool, Error> {
        self.position.acquire(|position| {
            let Some(receipt) = position.receipt(accesses) else {
                return Ok(false);
            };
            if !matches(receipt.sides) {
                return Err(Error::Scope);
            }
            if receipt.outcome != MaintenanceOutcome::settlement(cancel) {
                return Err(Error::Conflict);
            }
            Ok(true)
        })?
    }

    pub(super) fn accept(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; N],
        accesses: [AccessId; N],
        receiver: MaintenanceReceiver,
    ) -> Result<(), Error> {
        let position = self.position(held);
        let (sides, ids) = position.active().ok_or(Error::Gone)?;
        if ids != accesses {
            return Err(Error::Scope);
        }
        if !matches!(position, Position::Prepared(_)) {
            return Err(Error::Conflict);
        }
        for (side, cell) in sides.into_iter().zip(cells) {
            side.holding.check_receiver(held, cell, Some(receiver))?;
        }
        let Position::Prepared(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted receiver");
        };
        let accesses = match access::accept_all(held, cells, work.accesses) {
            Ok(accesses) => accesses,
            Err((error, accesses)) => {
                // Custody only moved into this protected local operation.
                // Restore the original receiver before releasing its Turn.
                *self.position(held) = Position::Prepared(Work {
                    holdings: work.holdings,
                    accesses,
                });
                return Err(error.into());
            }
        };
        *self.position(held) = Position::Accepted(Work {
            holdings: work.holdings,
            accesses,
        });
        Ok(())
    }

    pub(super) fn claim(
        &'static self,
        ids: [AccessId; N],
    ) -> Result<Option<[RetainedBytes; N]>, Error> {
        self.position.acquire(|position| {
            if let Some(receipt) = position.receipt(ids) {
                return match receipt.outcome {
                    MaintenanceOutcome::Completed => Ok(None),
                    MaintenanceOutcome::Cancelled => Err(Error::Conflict),
                };
            }
            let (_, active) = position.active().ok_or(Error::Gone)?;
            if active != ids {
                return Err(Error::Scope);
            }
            let Position::Accepted(work) = position else {
                return Err(Error::Conflict);
            };
            let mut spans = [const { None }; N];
            for (span, access) in spans.iter_mut().zip(&work.accesses) {
                *span = Some(access.bytes().ok_or(cell::Error::Scope)?);
            }
            match self
                .effect
                .compare_exchange(READY, EXECUTING, Acquire, Acquire)
            {
                Ok(_) => Ok(Some(spans.map(|span| span.expect("checked retained span")))),
                Err(COMPLETED) => Ok(None),
                Err(EXECUTING) => Err(TurnAcquireError::Busy.into()),
                Err(_) => unreachable!("original effect state"),
            }
        })?
    }

    pub(super) fn complete(&self) {
        // The executor may never touch the mappings after this publication.
        self.effect.store(COMPLETED, Release);
    }

    pub(super) fn settle(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; N],
        accesses: [AccessId; N],
        receiver: MaintenanceReceiver,
        cancel: bool,
        registrations: [Option<Registration>; N],
    ) -> Result<(), Error> {
        let position = self.position(held);
        let outcome = MaintenanceOutcome::settlement(cancel);
        if let Some(receipt) = position.receipt(accesses) {
            return if receipt.outcome == outcome {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let (holdings, history) = position.settlement().ok_or(Error::Gone)?;
        if history.map(|side| side.access) != accesses {
            return Err(Error::Scope);
        }
        if position.registrations() != registrations {
            return Err(TurnAcquireError::Busy.into());
        }
        match position {
            Position::Prepared(_) if cancel => {}
            Position::Accepted(_) if !cancel && self.effect.load(Acquire) == COMPLETED => {}
            _ => return Err(Error::Conflict),
        }
        for (holding, cell) in holdings.into_iter().zip(cells) {
            holding.check_receiver(held, cell, Some(receiver))?;
        }
        if cancel {
            self.cancel_prepared(held, cells)?;
        } else {
            // The matching resident effect published actual completion.
            unsafe { self.finish_accepted(held, cells) }?;
        }
        for holding in holdings {
            holding.detach_receiver(held, receiver);
        }
        *self.position(held) = Position::Settled(Receipt {
            sides: history,
            outcome,
        });
        Ok(())
    }

    // Keep the mutually exclusive material moves and their large failure
    // returns in separate frames. The AArch64 Debug cancellation chain
    // exceeded its resident dispatcher stack when both were in settle.
    #[inline(never)]
    fn cancel_prepared(&self, held: &mut TurnAccess<'_>, cells: [CellRef; N]) -> Result<(), Error> {
        let Position::Prepared(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted prepared receiver");
        };
        if let Err((error, accesses)) = access::cancel_all(held, cells, work.accesses) {
            *self.position(held) = Position::Prepared(Work {
                holdings: work.holdings,
                accesses,
            });
            return Err(error.into());
        }
        Ok(())
    }

    /// # Safety
    /// The exact accepted effect published completion in the same Turn.
    /// Every Holding remains protected until its receiver edge is detached.
    #[inline(never)]
    unsafe fn finish_accepted(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; N],
    ) -> Result<(), Error> {
        let Position::Accepted(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted accepted receiver");
        };
        // Cell checks every side before returning any physical mapping.
        if let Err((error, accesses)) = unsafe { access::finish_all(held, cells, work.accesses) } {
            *self.position(held) = Position::Accepted(Work {
                holdings: work.holdings,
                accesses,
            });
            return Err(error.into());
        }
        Ok(())
    }

    pub(super) fn recover(
        &self,
        access: AccessId,
        receiver: MaintenanceReceiver,
        mode: TurnMode,
    ) -> Result<MaintenanceOutcome, Error> {
        let original = self.position.acquire(|position| {
            if let Position::Settled(receipt) = position {
                return if receipt.sides.iter().any(|side| side.access == access) {
                    Ok(Err(receipt.outcome))
                } else {
                    Err(Error::Scope)
                };
            }
            let (sides, ids) = position.active().ok_or(Error::Gone)?;
            if !ids.contains(&access) {
                return Err(Error::Scope);
            }
            let cancel = matches!(position, Position::Prepared(_));
            if !cancel && self.effect.load(Acquire) != COMPLETED {
                return Err(TurnAcquireError::Busy.into());
            }
            Ok(Ok((sides, ids, cancel, position.registrations())))
        })??;
        let (sides, ids, cancel, registrations) = match original {
            Ok(original) => original,
            Err(outcome) => return Ok(outcome),
        };
        let result = (|| {
            let mut candidates = [None; N];
            for (candidate, side) in candidates.iter_mut().zip(sides) {
                *candidate = Some(side.holding.discover()?);
            }
            let candidates =
                candidates.map(|candidate| candidate.expect("one original plan per side"));
            let mut work = TurnWorkspace::<7>::new();
            let mut plan = work.plan();
            self.plan(&mut plan);
            for original in registrations.into_iter().flatten() {
                original.plan_branch(&mut plan);
            }
            for candidate in candidates {
                candidate.plan(&mut plan);
            }
            plan.acquire(mode, |held| {
                let cells = candidates.map(|candidate| candidate.reference());
                self.settle(held, cells, ids, receiver, cancel, registrations)?;
                Ok(MaintenanceOutcome::settlement(cancel))
            })?
        })();
        match result {
            Ok(outcome) => Ok(outcome),
            // Another recovery may have retired both Holdings between the
            // receiver snapshot and collection of the original Cells.
            Err(error) => self.receipt(ids).ok().flatten().ok_or(error),
        }
    }
}

impl Flat {
    /// Recover the original in-flight receiver through the Holding and check
    /// its registration with the Cell. An independent worker can settle it
    /// after either controller or the initiating caller disappears.
    pub fn maintenance_receiver(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MaintenanceReceiver, Error> {
        self.with_holding(expected, mode, |held, cell| {
            let receiver = self
                .locked(held)?
                .original(expected)?
                .maintenance
                .and_then(|binding| binding.receiver)
                .ok_or(Error::Scope)?;
            cell.check_maintenance_receiver(held, id, access, receiver.id())?;
            Ok(receiver)
        })
    }
}
