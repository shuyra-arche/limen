//! Original participant custody, byte-effect claim and exact recovery.

use core::{
    array, mem,
    sync::atomic::{
        AtomicU8,
        Ordering::{Acquire, Relaxed, Release},
    },
};

use super::super::{Error, Flat, FlatSlot, HeldAt, Holding};
use super::{MaintenanceCopy, MaintenanceZero, ObservedSlice};
use crate::{
    basis::cell::{
        self, AccessId, CellRef, MaintenanceId, Rights,
        maintenance::access::{AcceptedAccess, AccessSpec, PreparedAccess, ReceiverId},
    },
    metal::{
        memory::access::treaty::ram::RetainedBytes,
        sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

#[derive(Clone, Copy)]
pub(super) struct HoldingRef {
    slot: &'static FlatSlot,
    held: HeldAt,
}

impl HoldingRef {
    pub(super) fn new(flat: &Flat, held: HeldAt) -> Self {
        assert_eq!(flat.id, held.flat);
        Self {
            slot: flat.slot,
            held,
        }
    }

    fn locked<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Holding, cell::Error> {
        let state = held.access(&self.slot.state).ok_or(cell::Error::Scope)?;
        state
            .check_instance(self.held.flat)
            .map_err(|_| cell::Error::Scope)?;
        state
            .original_mut(self.held)
            .map_err(|_| cell::Error::Scope)
    }

    fn reference(self) -> Result<CellRef, cell::Error> {
        self.slot.state.acquire(|state| {
            state
                .check_instance(self.held.flat)
                .map_err(|_| cell::Error::Scope)?;
            let original = state.original(self.held).map_err(|_| cell::Error::Scope)?;
            Ok(original.cell.reference())
        })?
    }

    fn check_receiver(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellRef,
        expected: Option<MaintenanceReceiver>,
    ) -> Result<(), cell::Error> {
        let original = self.locked(held)?;
        let binding = original.maintenance.ok_or(cell::Error::Scope)?;
        if original.cell.id() != cell.id() {
            return Err(cell::Error::Scope);
        }
        if binding.receiver != expected {
            return Err(if expected.is_none() {
                cell::Error::Access
            } else {
                cell::Error::Scope
            });
        }
        Ok(())
    }

    fn set_receiver(self, held: &mut TurnAccess<'_>, receiver: Option<MaintenanceReceiver>) {
        self.locked(held)
            .expect("preflighted Holding")
            .maintenance
            .as_mut()
            .expect("preflighted maintenance")
            .receiver = receiver;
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
            held: self.holding.held,
            round: self.physical.round,
            after: self.physical.after,
            control: self.physical.control,
            authority: self.physical.authority,
            range: self.physical.range,
        }
    }

    fn history(self, access: AccessId) -> History {
        History {
            held: self.holding.held,
            round: self.physical.round,
            access,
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

    /// Cancel an original preparation or finish an already completed effect.
    /// An accepted effect still waiting or executing retains its material.
    pub fn recover(
        self,
        access: AccessId,
        mode: TurnMode,
    ) -> Result<MaintenanceOutcome, cell::Error> {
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
    ) -> Result<MaintenanceOutcome, cell::Error> {
        match self.recover(access, mode) {
            Err(cell::Error::Acquire(TurnAcquireError::Busy)) => {}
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
    ) -> Result<[AccessId; N], cell::Error> {
        if !matches!(self.position(held), Position::Empty) {
            return Err(cell::Error::Occupied);
        }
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
            sides[index].holding.set_receiver(held, Some(receiver));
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

    pub(super) fn observe(&self) -> Result<Option<[AccessId; N]>, cell::Error> {
        Ok(self
            .position
            .acquire(|position| position.active().map(|(_, accesses)| accesses))?)
    }

    pub(super) fn original_operation(
        &self,
        access: AccessId,
    ) -> Result<[AccessId; N], cell::Error> {
        self.position.acquire(|position| {
            let ids = match position {
                Position::Settled(receipt) => receipt.sides.map(|side| side.access),
                _ => position.active().ok_or(cell::Error::Scope)?.1,
            };
            ids.contains(&access)
                .then_some(ids)
                .ok_or(cell::Error::Scope)
        })?
    }

    pub(super) fn slices(
        &self,
        accesses: [AccessId; N],
    ) -> Result<[ObservedSlice; N], cell::Error> {
        self.position.acquire(|position| {
            let (sides, ids) = position.active().ok_or(cell::Error::Scope)?;
            if ids != accesses {
                return Err(cell::Error::Scope);
            }
            Ok(sides.map(Side::slice))
        })?
    }

    pub(super) fn receipt(
        &self,
        accesses: [AccessId; N],
    ) -> Result<Option<MaintenanceOutcome>, cell::Error> {
        Ok(self
            .position
            .acquire(|position| position.receipt(accesses).map(|receipt| receipt.outcome))?)
    }

    pub(super) fn acknowledge(&self, accesses: [AccessId; N]) -> Result<(), cell::Error> {
        self.position.acquire(|position| {
            position.receipt(accesses).ok_or(cell::Error::Scope)?;
            *position = Position::Empty;
            Ok(())
        })?
    }

    pub(super) fn replay(
        &self,
        accesses: [AccessId; N],
        cancel: bool,
        matches: impl FnOnce([History; N]) -> bool,
    ) -> Result<bool, cell::Error> {
        self.position.acquire(|position| {
            let Some(receipt) = position.receipt(accesses) else {
                return Ok(false);
            };
            if !matches(receipt.sides) {
                return Err(cell::Error::Scope);
            }
            if receipt.outcome != MaintenanceOutcome::settlement(cancel) {
                return Err(cell::Error::Access);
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
    ) -> Result<(), cell::Error> {
        let position = self.position(held);
        let (sides, ids) = position.active().ok_or(cell::Error::Scope)?;
        if ids != accesses {
            return Err(cell::Error::Scope);
        }
        let Position::Prepared(work) = position else {
            return Err(cell::Error::Access);
        };
        let checks = work.accesses.each_ref().map(PreparedAccess::check);
        for ((side, cell), check) in sides.into_iter().zip(cells).zip(checks) {
            side.holding.check_receiver(held, cell, Some(receiver))?;
            cell.check_acceptance(held, check)?;
        }
        let Position::Prepared(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted receiver");
        };
        let mut prepared = work.accesses.into_iter();
        let accesses = array::from_fn(|index| {
            cells[index].accept_work(held, prepared.next().expect("original preparation"))
        });
        *self.position(held) = Position::Accepted(Work {
            holdings: sides.map(|side| side.holding),
            accesses,
        });
        Ok(())
    }

    pub(super) fn claim(
        &'static self,
        ids: [AccessId; N],
    ) -> Result<Option<[RetainedBytes; N]>, cell::Error> {
        self.position.acquire(|position| {
            if let Some(receipt) = position.receipt(ids) {
                return match receipt.outcome {
                    MaintenanceOutcome::Completed => Ok(None),
                    MaintenanceOutcome::Cancelled => Err(cell::Error::Access),
                };
            }
            let (_, active) = position.active().ok_or(cell::Error::Scope)?;
            if active != ids {
                return Err(cell::Error::Scope);
            }
            let Position::Accepted(work) = position else {
                return Err(cell::Error::Access);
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
    ) -> Result<(), cell::Error> {
        let position = self.position(held);
        let outcome = MaintenanceOutcome::settlement(cancel);
        if let Some(receipt) = position.receipt(accesses) {
            return if receipt.outcome == outcome {
                Ok(())
            } else {
                Err(cell::Error::Access)
            };
        }
        let (sides, ids) = position.active().ok_or(cell::Error::Scope)?;
        if ids != accesses {
            return Err(cell::Error::Scope);
        }
        let checks = match position {
            Position::Prepared(work) if cancel => {
                work.accesses.each_ref().map(PreparedAccess::check)
            }
            Position::Accepted(work) if !cancel && self.effect.load(Acquire) == COMPLETED => {
                work.accesses.each_ref().map(AcceptedAccess::check)
            }
            _ => return Err(cell::Error::Access),
        };
        for ((side, cell), check) in sides.into_iter().zip(cells).zip(checks) {
            side.holding.check_receiver(held, cell, Some(receiver))?;
            if cancel {
                cell.check_cancellation(held, check)?;
            } else {
                cell.check_finish(held, check)?;
            }
        }
        let history = array::from_fn(|index| sides[index].history(accesses[index]));
        let work = mem::replace(self.position(held), Position::Empty);
        match work {
            Position::Prepared(work) => {
                for (cell, access) in cells.into_iter().zip(work.accesses) {
                    cell.cancel_access(held, access);
                }
            }
            Position::Accepted(work) => {
                for (cell, access) in cells.into_iter().zip(work.accesses) {
                    // The matching resident effect has published real completion.
                    unsafe { cell.finish_access(held, access) };
                }
            }
            _ => unreachable!("preflighted active receiver"),
        }
        for side in sides {
            side.holding.set_receiver(held, None);
        }
        *self.position(held) = Position::Settled(Receipt {
            sides: history,
            outcome,
        });
        Ok(())
    }

    pub(super) fn recover(
        &self,
        access: AccessId,
        receiver: MaintenanceReceiver,
        mode: TurnMode,
    ) -> Result<MaintenanceOutcome, cell::Error> {
        let original = self.position.acquire(|position| {
            if let Position::Settled(receipt) = position {
                return if receipt.sides.iter().any(|side| side.access == access) {
                    Ok(Err(receipt.outcome))
                } else {
                    Err(cell::Error::Scope)
                };
            }
            let (sides, ids) = position.active().ok_or(cell::Error::Scope)?;
            if !ids.contains(&access) {
                return Err(cell::Error::Scope);
            }
            let cancel = matches!(position, Position::Prepared(_));
            if !cancel && self.effect.load(Acquire) != COMPLETED {
                return Err(TurnAcquireError::Busy.into());
            }
            Ok(Ok((sides, ids, cancel)))
        })??;
        let (sides, ids, cancel) = match original {
            Ok(original) => original,
            Err(outcome) => return Ok(outcome),
        };
        let result = (|| {
            let mut cells = [None; N];
            for (cell, side) in cells.iter_mut().zip(sides) {
                *cell = Some(side.holding.reference()?);
            }
            let cells = cells.map(|cell| cell.expect("one original Cell per side"));
            let mut work = TurnWorkspace::<5>::new();
            let mut plan = work.plan();
            self.plan(&mut plan);
            for (side, cell) in sides.into_iter().zip(cells) {
                let _ = plan.insert(&side.holding.slot.state);
                cell.slot().plan(&mut plan);
            }
            plan.acquire(mode, |held| {
                self.settle(held, cells, ids, receiver, cancel)?;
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
                .ok_or(cell::Error::Scope)?;
            cell.check_maintenance_receiver(held, id, access, receiver.id())?;
            Ok(receiver)
        })
    }
}
