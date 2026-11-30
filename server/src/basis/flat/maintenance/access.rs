//! Resident Flat maintenance operations and their ordinary Turn boundaries.

use super::*;
use crate::basis::cell::maintenance::access::{
    AcceptedAccess, AccessSpec, PreparedAccess, ReceiverId,
};
use crate::metal::memory::access::treaty::ram::RetainedBytes;
use core::{
    array, mem,
    sync::atomic::{
        AtomicU8,
        Ordering::{Acquire, Relaxed, Release},
    },
};

#[derive(Clone, Copy)]
pub(super) struct ObservedSlice {
    pub(super) held: HeldAt,
    pub(super) round: MaintenanceId,
    pub(super) after: Option<AccessId>,
    pub(super) control: ControlRef,
    pub(super) authority: &'static CellConstruction,
    pub(super) range: ByteRange,
}

impl ObservedSlice {
    fn physical(self) -> AccessSpec {
        AccessSpec {
            round: self.round,
            after: self.after,
            control: self.control,
            authority: self.authority,
            range: self.range,
        }
    }
}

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
    Zero(&'static MaintenanceAccess),
    Copy(&'static MaintenanceCopy),
}

impl MaintenanceReceiver {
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
            Self::Copy(receiver) => receiver.recover(access, mode),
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
    round: MaintenanceId,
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
pub(super) struct Resident<const N: usize> {
    position: TurnLock<Position<N>>,
    effect: AtomicU8,
}

impl<const N: usize> Resident<N> {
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

/// Prepaid position and history for one original zero operation.
pub struct MaintenanceAccess(Resident<1>);

impl MaintenanceAccess {
    pub const fn new() -> Self {
        Self(Resident::new())
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<AccessId>, cell::Error> {
        Ok(self.0.observe()?.map(|[access]| access))
    }

    pub fn receipt(&self, access: AccessId) -> Result<Option<MaintenanceOutcome>, cell::Error> {
        self.0.receipt([access])
    }

    pub fn acknowledge(&self, access: AccessId) -> Result<(), cell::Error> {
        self.0.acknowledge([access])
    }

    fn slice(&self, access: AccessId) -> Result<ObservedSlice, cell::Error> {
        Ok(self.0.slices([access])?[0])
    }

    fn replay(
        &self,
        at: HeldAt,
        round: MaintenanceId,
        access: AccessId,
        cancel: bool,
    ) -> Result<bool, cell::Error> {
        self.0.replay([access], cancel, |[side]| {
            side.held == at && side.round == round
        })
    }

    /// Perform the original accepted write outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the original coherent-RAM qualification and exclude
    /// conflicting access until completion is published.
    pub unsafe fn clear(&'static self, access: AccessId) -> Result<(), cell::Error> {
        if let Some([bytes]) = self.0.claim([access])? {
            unsafe { bytes.clear() };
            self.0.complete();
        }
        Ok(())
    }
}

impl Default for MaintenanceAccess {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    /// Bind an actual grouped holder to this Flat's retained founding issue.
    /// Preparing or accepting bytes still checks the exact round and window
    /// under the joint Turn. An observer cannot obtain this actuator.
    pub fn recovery_maintenance_control(
        &self,
        holder: RecoveryHolding,
        mode: TurnMode,
    ) -> Result<MaintenanceControl, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        holder.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let issue = self.recovery_issue_locked(held)?;
            let permit = holder.resolve(held, issue, self.id)?;
            if !matches!(
                permit.role(),
                RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain
            ) {
                return Err(Error::Scope);
            }
            Ok(MaintenanceControl::recovery(holder, issue))
        })?
    }

    pub(in crate::basis::flat) fn check_maintenance_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        control: MaintenanceControl,
    ) -> Result<(), Error> {
        if let Some(ordinary) = control.ordinary_holding() {
            return self.check_right(
                held,
                expected,
                ordinary.reference(),
                FlatRight::Maintain,
                true,
            );
        }
        let (holding, issue) = control
            .recovery_holding()
            .expect("grouped maintenance role");
        self.check_recovery_maintenance_access_locked(held, expected, &holding, issue)
    }

    fn with_maintenance_authority<R>(
        &self,
        expected: HeldAt,
        control: MaintenanceControl,
        authority: &CellConstruction,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, CellRef) -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.with_holding_plan::<{ 4 + HOLDING_TURNS }, _>(
            expected,
            mode,
            |plan| {
                control.plan(plan)?;
                authority.plan_disposition(plan);
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| {
                self.check_maintenance_access_locked(held, expected, control)?;
                apply(held, cell)
            },
        )
    }

    /// Prepare one bounded zero operation under the real current direct
    /// byte grant. It consumes the old stable boundary and reserves the
    /// original exception slot, without exposing any storage.
    pub fn prepare_zero(
        &self,
        slice: MaintenanceSlice<impl Into<MaintenanceControl>>,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let (slice, control) = slice.observe_control();
        self.with_maintenance_authority(
            slice.held,
            control,
            slice.authority,
            receiver,
            mode,
            |held, cell| {
                let boundary = content::ContentBoundary {
                    held: slice.held,
                    maintenance: slice.round,
                    after: slice.after,
                };
                let cancellation = self.plan_content_access_locked(held, boundary)?;
                let [access] = receiver.0.prepare(
                    held,
                    [Side::new(self, slice)],
                    [cell],
                    [Rights::WRITE],
                    MaintenanceReceiver::Zero(receiver),
                )?;
                self.publish_content_access_locked(held, boundary, cancellation);
                Ok(access)
            },
        )
    }

    /// Accept the exact prepared zero only while the original direct
    /// byte grant is still live. The receiver retains the actual mapping.
    pub fn accept_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        control: impl Into<MaintenanceControl>,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let control = control.into();
        let original = receiver.slice(access)?;
        if original.held != expected
            || original.round != id
            || original.control != control.reference().physical()
        {
            return Err(Error::Scope);
        }
        self.with_maintenance_authority(
            expected,
            control,
            original.authority,
            receiver,
            mode,
            |held, cell| {
                Ok(receiver.0.accept(
                    held,
                    [cell],
                    [access],
                    MaintenanceReceiver::Zero(receiver),
                )?)
            },
        )
    }

    pub fn cancel_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, true, mode)
    }

    /// Finish the original completed operation even when its grant or
    /// Flat ordinary admission has closed. The next synchronization
    /// must match this exact AccessId.
    pub fn finish_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_zero(expected, id, access, receiver, false, mode)
    }

    fn settle_zero(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        cancel: bool,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if expected.flat != self.id {
            return Err(Error::Scope);
        }
        if receiver.replay(expected, id, access, cancel)? {
            return Ok(());
        }
        let original = match receiver.slice(access) {
            Ok(original) => original,
            Err(error) => {
                if receiver.replay(expected, id, access, cancel)? {
                    return Ok(());
                }
                return Err(error.into());
            }
        };
        if original.held != expected || original.round != id {
            return Err(cell::Error::Scope.into());
        }
        self.with_holding_plan::<3, _>(
            expected,
            mode,
            |plan| {
                receiver.plan(plan);
                Ok(())
            },
            |held, cell| {
                Ok(receiver.0.settle(
                    held,
                    [cell],
                    [access],
                    MaintenanceReceiver::Zero(receiver),
                    cancel,
                )?)
            },
        )
    }
}
