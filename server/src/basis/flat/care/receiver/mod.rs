//! Original participant custody and prepaid outcome of a maintenance receiver.
mod effect;
mod settlement;
use effect::{COMPLETED, READY};

use core::{
    array, mem,
    sync::atomic::{AtomicU8, Ordering::Relaxed},
};

use crate::basis::flat::care::{CareCopy, CareZero, ObservedSlice};
use crate::basis::flat::{Error, Flat, HeldAt, slot::reference::SlotLocator};
use crate::{
    basis::{
        cell::{
            CareId, CellLocator, Rights, UseId,
            care::usage::{self, AccessSpec, AdoptedUse, IssuedUse, ReceiverId},
        },
        pend::{self, Registration},
    },
    metal::sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    },
};

impl SlotLocator {
    fn check_receiver(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellLocator,
        expected: Option<CareReceiver>,
    ) -> Result<(), Error> {
        self.candidate(cell).cell(held)?;
        let binding = self.locked(held)?.care().ok_or(Error::Scope)?;
        if binding.receiver != expected {
            return Err(if expected.is_none() {
                Error::Conflict
            } else {
                Error::Scope
            });
        }
        Ok(())
    }

    fn attach_receiver(self, held: &mut TurnAccess<'_>, receiver: CareReceiver) {
        self.locked(held)
            .expect("preflighted Holding")
            .care_mut()
            .expect("preflighted maintenance")
            .attach(receiver);
    }

    fn detach_receiver(self, held: &mut TurnAccess<'_>, receiver: CareReceiver) {
        self.locked(held)
            .expect("preflighted Holding")
            .care_mut()
            .expect("preflighted maintenance")
            .detach(receiver);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Side {
    holding: SlotLocator,
    physical: AccessSpec,
}

impl Side {
    pub(super) fn new(flat: &Flat, slice: ObservedSlice) -> Self {
        Self {
            holding: SlotLocator::new(flat, slice.held),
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
pub enum CareOutcome {
    Cancelled,
    Completed,
}

#[derive(Clone, Copy)]
pub(super) enum Exit {
    Abort,
    Finish,
}

impl Exit {
    fn outcome(self) -> CareOutcome {
        match self {
            Self::Abort => CareOutcome::Cancelled,
            Self::Finish => CareOutcome::Completed,
        }
    }
}

/// The actual Flat receiver and its original recovery entry.
#[derive(Clone, Copy)]
pub enum CareReceiver {
    Zero(&'static CareZero),
    Copy(&'static CareCopy),
}

impl CareReceiver {
    // Cell compares this stable nonzero receiver address with its original round
    // and UseId. Recovery takes the actual reference from the checked Holding.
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
                    let mut pins = [const { None }; 1];
                    let mut plan = workspace.plan_with_pins(&mut pins);
                    edge.plan_branch(&mut plan)?;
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
    pub fn recover(self, access: UseId, mode: TurnMode) -> Result<CareOutcome, Error> {
        match self {
            Self::Zero(receiver) => receiver.0.recover::<5>(access, self, mode),
            Self::Copy(receiver) => receiver.0.recover::<9>(access, self, mode),
        }
    }

    /// Advance the original operation from either of its registered sides.
    ///
    /// # Safety
    /// The caller preserves the originally admitted coherent RAM mapping
    /// and exclusion for the entire effect. This may perform the accepted
    /// byte operation if no other executor has started it.
    pub unsafe fn advance(self, access: UseId, mode: TurnMode) -> Result<CareOutcome, Error> {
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

impl PartialEq for CareReceiver {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for CareReceiver {}

struct Work<T, const N: usize> {
    holdings: [SlotLocator; N],
    accesses: [T; N],
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct History {
    pub(super) held: HeldAt,
    pub(super) round: CareId,
    access: UseId,
}

#[derive(Clone, Copy)]
struct Receipt<const N: usize> {
    sides: [History; N],
    outcome: CareOutcome,
}

// An observation used only to collect the original settlement locks. A
// prepared operation has no registrations; an accepted operation has all
// of them. The final Turn still revalidates every original side.
#[derive(Clone, Copy)]
struct SettlementSide {
    holding: SlotLocator,
    round: CareId,
    access: UseId,
}

impl SettlementSide {
    fn history(self) -> History {
        History {
            held: self.holding.at,
            round: self.round,
            access: self.access,
        }
    }
}

struct Settlement<const N: usize> {
    sides: [SettlementSide; N],
    registrations: Option<[Registration; N]>,
}

impl<const N: usize> Settlement<N> {
    fn ids(&self) -> [UseId; N] {
        self.sides.map(|side| side.access)
    }

    fn history(&self) -> [History; N] {
        self.sides.map(SettlementSide::history)
    }
}

enum Position<const N: usize> {
    Empty,
    Prepared(Work<IssuedUse, N>),
    Accepted(Work<AdoptedUse, N>),
    Settled(Receipt<N>),
}

impl<const N: usize> Position<N> {
    fn ids(&self) -> Option<[UseId; N]> {
        match self {
            Self::Prepared(work) => Some(work.accesses.each_ref().map(IssuedUse::id)),
            Self::Accepted(work) => Some(work.accesses.each_ref().map(AdoptedUse::id)),
            _ => None,
        }
    }

    fn slices(&self) -> Option<[ObservedSlice; N]> {
        match self {
            Self::Prepared(work) => Some(array::from_fn(|index| {
                Side {
                    holding: work.holdings[index],
                    physical: work.accesses[index].spec(),
                }
                .slice()
            })),
            Self::Accepted(work) => Some(array::from_fn(|index| {
                Side {
                    holding: work.holdings[index],
                    physical: work.accesses[index].spec(),
                }
                .slice()
            })),
            _ => None,
        }
    }

    fn settlement(&self) -> Option<Settlement<N>> {
        match self {
            Self::Prepared(work) => Some(Settlement {
                sides: array::from_fn(|index| SettlementSide {
                    holding: work.holdings[index],
                    round: work.accesses[index].round(),
                    access: work.accesses[index].id(),
                }),
                registrations: None,
            }),
            Self::Accepted(work) => Some(Settlement {
                sides: array::from_fn(|index| SettlementSide {
                    holding: work.holdings[index],
                    round: work.accesses[index].round(),
                    access: work.accesses[index].id(),
                }),
                registrations: Some(work.accesses.each_ref().map(AdoptedUse::registration)),
            }),
            _ => None,
        }
    }

    fn receipt(&self, accesses: [UseId; N]) -> Option<Receipt<N>> {
        match self {
            Self::Settled(receipt) if receipt.sides.map(|side| side.access) == accesses => {
                Some(*receipt)
            }
            _ => None,
        }
    }
}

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
        cells: [CellLocator; N],
        rights: [Rights; N],
        receiver: CareReceiver,
    ) -> Result<[UseId; N], Error> {
        if !matches!(self.position(held), Position::Empty) {
            return Err(Error::Conflict);
        }
        usage::check_distinct(&cells)?;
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
        let ids = accesses.each_ref().map(IssuedUse::id);
        self.effect.store(READY, Relaxed);
        *self.position(held) = Position::Prepared(Work {
            holdings: sides.map(|side| side.holding),
            accesses,
        });
        Ok(ids)
    }

    pub(super) fn observe(&self) -> Result<Option<[UseId; N]>, Error> {
        Ok(self.position.acquire(|position| position.ids())?)
    }

    pub(super) fn original_operation(&self, access: UseId) -> Result<[UseId; N], Error> {
        self.position.acquire(|position| {
            let ids = match position {
                Position::Settled(receipt) => receipt.sides.map(|side| side.access),
                _ => position.ids().ok_or(Error::Gone)?,
            };
            ids.contains(&access).then_some(ids).ok_or(Error::Scope)
        })?
    }

    pub(super) fn slices(&self, accesses: [UseId; N]) -> Result<[ObservedSlice; N], Error> {
        self.position.acquire(|position| {
            if position.ids().ok_or(Error::Gone)? != accesses {
                return Err(Error::Scope);
            }
            position.slices().ok_or(Error::Gone)
        })?
    }

    fn access_for_registration(&self, original: Registration) -> Result<Option<UseId>, Error> {
        Ok(self.position.acquire(|position| match position {
            Position::Accepted(work) => work
                .accesses
                .iter()
                .find(|access| access.registration() == original)
                .map(AdoptedUse::id),
            _ => None,
        })?)
    }

    pub(super) fn receipt(&self, accesses: [UseId; N]) -> Result<Option<CareOutcome>, Error> {
        Ok(self
            .position
            .acquire(|position| position.receipt(accesses).map(|receipt| receipt.outcome))?)
    }

    pub(super) fn acknowledge(&self, accesses: [UseId; N]) -> Result<(), Error> {
        self.position.acquire(|position| {
            position.receipt(accesses).ok_or(Error::Scope)?;
            *position = Position::Empty;
            Ok(())
        })?
    }

    fn replay(
        &self,
        accesses: [UseId; N],
        exit: Exit,
        matches: impl FnOnce([History; N]) -> bool,
    ) -> Result<bool, Error> {
        self.position.acquire(|position| {
            let Some(receipt) = position.receipt(accesses) else {
                return Ok(false);
            };
            if !matches(receipt.sides) {
                return Err(Error::Scope);
            }
            if receipt.outcome != exit.outcome() {
                return Err(Error::Conflict);
            }
            Ok(true)
        })?
    }

    pub(super) fn accept(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        accesses: [UseId; N],
        receiver: CareReceiver,
    ) -> Result<(), Error> {
        let position = self.position(held);
        if position.ids().ok_or(Error::Gone)? != accesses {
            return Err(Error::Scope);
        }
        let Position::Prepared(work) = position else {
            return Err(Error::Conflict);
        };
        let holdings = work.holdings;
        for (holding, cell) in holdings.into_iter().zip(cells) {
            holding.check_receiver(held, cell, Some(receiver))?;
        }
        let Position::Prepared(work) = mem::replace(self.position(held), Position::Empty) else {
            unreachable!("preflighted receiver");
        };
        let accesses = match usage::accept_all(held, cells, work.accesses) {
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
}

impl Flat {
    /// Recover the original in-flight receiver through the Holding and check
    /// its registration with the Cell. An independent worker can settle it
    /// after either controller or the initiating caller disappears.
    pub fn maintenance_receiver(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        mode: TurnMode,
    ) -> Result<CareReceiver, Error> {
        self.with_holding(expected, mode, |held, cell| {
            let receiver = self
                .locked(held)?
                .original(expected)?
                .care()
                .and_then(|binding| binding.receiver)
                .ok_or(Error::Scope)?;
            cell.check_maintenance_receiver(held, id, access, receiver.id())?;
            Ok(receiver)
        })
    }
}
