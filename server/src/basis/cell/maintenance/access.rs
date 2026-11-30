//! Exact bounded byte access of an original maintained Cell.
//! Zero and two-sided copy share the same exception, storage and settlement.

use core::{
    mem, ptr,
    sync::atomic::{AtomicU8, Ordering},
};
use limen_treaty::model::ByteRange;

use super::{
    MaintenanceControl, MaintenanceControlRef, MaintenanceCopy, MaintenanceId, MaintenanceMode,
    MaintenancePhase, phase, set_phase,
};
use crate::{
    basis::{
        cell::{
            AccessId, AccessPhase, AccessRecord, AccessState, CellAccess, CellConstruction,
            CellRef, Error, Generation, Key, Rights, Role, Slot, State, Storage, TurnAccess,
            full_range,
        },
        flat::{FlatPermit, HeldAt},
        pend::HoldingAccess,
    },
    metal::{
        memory::access::treaty::ram::{RetainedBytes, RetainedRange},
        sync::treaty::{TurnAcquireError, TurnLock, TurnPlan},
    },
};

const MAX_BYTES: u64 = 4096;

/// An exact stable boundary and independently authorized byte range.
/// This is an input to joint admission, not itself byte authority.
#[derive(Clone, Copy)]
pub struct MaintenanceSlice<C = HoldingAccess<FlatPermit>> {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub control: C,
    pub authority: &'static CellConstruction,
    pub range: ByteRange,
}

pub(in crate::basis) type ObservedSlice = MaintenanceSlice<MaintenanceControlRef>;

impl<C: Into<MaintenanceControl>> MaintenanceSlice<C> {
    pub(in crate::basis) fn observe_control(self) -> (ObservedSlice, MaintenanceControl) {
        let control = self.control.into();
        let observed = ObservedSlice {
            held: self.held,
            round: self.round,
            after: self.after,
            control: control.reference(),
            authority: self.authority,
            range: self.range,
        };
        (observed, control)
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

/// The Cell exception's actual permanent receiver. Copy sides share one
/// receiver and cannot be completed or detached independently.
#[derive(Clone, Copy)]
pub enum MaintenanceReceiver {
    Zero(&'static MaintenanceAccess),
    Copy(&'static MaintenanceCopy),
}

impl PartialEq for MaintenanceReceiver {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Zero(left), Self::Zero(right)) => ptr::eq(left, right),
            (Self::Copy(left), Self::Copy(right)) => ptr::eq(left, right),
            _ => false,
        }
    }
}

impl Eq for MaintenanceReceiver {}

pub(in crate::basis::cell) struct Exception {
    record: AccessRecord,
    receiver: MaintenanceReceiver,
}

#[derive(Clone, Copy)]
struct Original {
    slice: ObservedSlice,
    access: AccessId,
    rights: Rights,
}

pub(super) struct Work {
    original: Original,
    access: CellAccess,
    storage: Option<RetainedRange<'static>>,
}

/// Preflight of the next actual exception identity. The unchanged joint
/// Turn must cover publication into the original Cell and receiver.
pub(super) struct Plan(Original);

#[derive(Clone, Copy)]
struct Receipt<const SIDES: usize> {
    originals: [Original; SIDES],
    outcome: MaintenanceOutcome,
}

enum Position<const SIDES: usize> {
    Empty,
    Active([Work; SIDES]),
    Settled(Receipt<SIDES>),
}

impl<const SIDES: usize> Position<SIDES> {
    fn active(&self, accesses: [AccessId; SIDES]) -> Result<&[Work; SIDES], Error> {
        match self {
            Self::Active(work) if accesses == work.each_ref().map(|side| side.access.id) => {
                Ok(work)
            }
            _ => Err(Error::Scope),
        }
    }

    fn originals(&self, accesses: [AccessId; SIDES]) -> Result<[Original; SIDES], Error> {
        if let Self::Settled(receipt) = self
            && accesses == receipt.originals.map(|side| side.access)
        {
            return Ok(receipt.originals);
        }
        Ok(self.active(accesses)?.each_ref().map(|work| work.original))
    }

    fn receipt(&self, accesses: [AccessId; SIDES]) -> Option<Receipt<SIDES>> {
        match self {
            Self::Settled(receipt) if accesses == receipt.originals.map(|side| side.access) => {
                Some(*receipt)
            }
            _ => None,
        }
    }
}

const READY: u8 = 0;
const EXECUTING: u8 = 1;
const COMPLETED: u8 = 2;

/// One explicitly supplied operation, including its terminal result position.
/// Only the completion word is updated outside the receiver's Turn.
pub(super) struct Resident<const SIDES: usize> {
    position: TurnLock<Position<SIDES>>,
    effect: AtomicU8,
}

impl<const SIDES: usize> Resident<SIDES> {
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

    fn position<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut Position<SIDES> {
        held.access(&self.position)
            .expect("original maintenance receiver")
    }

    pub(super) fn check_empty(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if !matches!(self.position(held), Position::Empty) {
            return Err(Error::Occupied);
        }
        Ok(())
    }

    pub(super) fn publish(
        &self,
        held: &mut TurnAccess<'_>,
        work: [Work; SIDES],
    ) -> [AccessId; SIDES] {
        let accesses = work.each_ref().map(|side| side.access.id);
        self.effect.store(READY, Ordering::Relaxed);
        *self.position(held) = Position::Active(work);
        accesses
    }

    pub(super) fn observe(&self) -> Result<Option<[AccessId; SIDES]>, Error> {
        Ok(self.position.acquire(|position| match position {
            Position::Active(work) => Some(work.each_ref().map(|side| side.access.id)),
            _ => None,
        })?)
    }

    pub(super) fn original_operation(&self, access: AccessId) -> Result<[AccessId; SIDES], Error> {
        self.position.acquire(|position| {
            let accesses = match position {
                Position::Empty => return Err(Error::Scope),
                Position::Active(work) => work.each_ref().map(|side| side.access.id),
                Position::Settled(receipt) => receipt.originals.map(|side| side.access),
            };
            if !accesses.contains(&access) {
                return Err(Error::Scope);
            }
            Ok(accesses)
        })?
    }

    pub(super) fn slices(
        &self,
        accesses: [AccessId; SIDES],
    ) -> Result<[ObservedSlice; SIDES], Error> {
        self.position
            .acquire(|position| Ok(position.originals(accesses)?.map(|original| original.slice)))?
    }

    pub(super) fn receipt(
        &self,
        accesses: [AccessId; SIDES],
    ) -> Result<Option<MaintenanceOutcome>, Error> {
        Ok(self
            .position
            .acquire(|position| position.receipt(accesses).map(|receipt| receipt.outcome))?)
    }

    pub(super) fn acknowledge(&self, accesses: [AccessId; SIDES]) -> Result<(), Error> {
        self.position.acquire(|position| {
            position.receipt(accesses).ok_or(Error::Scope)?;
            *position = Position::Empty;
            Ok(())
        })?
    }

    pub(super) fn replay(
        &self,
        accesses: [AccessId; SIDES],
        cancel: bool,
        matches: impl FnOnce([ObservedSlice; SIDES]) -> bool,
    ) -> Result<bool, Error> {
        self.position.acquire(|position| {
            let Some(receipt) = position.receipt(accesses) else {
                return Ok(false);
            };
            if !matches(receipt.originals.map(|original| original.slice)) {
                return Err(Error::Scope);
            }
            if receipt.outcome != MaintenanceOutcome::settlement(cancel) {
                return Err(Error::Access);
            }
            Ok(true)
        })?
    }

    pub(super) fn accept(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; SIDES],
        accesses: [AccessId; SIDES],
        controls: [MaintenanceControl; SIDES],
        receiver: MaintenanceReceiver,
    ) -> Result<(), Error> {
        let originals = {
            let work = self.position(held).active(accesses)?;
            if work.iter().any(|side| side.storage.is_some()) {
                return Err(Error::Access);
            }
            work.each_ref().map(|side| side.original)
        };
        for ((cell, original), control) in cells.into_iter().zip(originals).zip(controls) {
            cell.check_acceptance(held, original, control, receiver)?;
        }
        // Transfer both actual mappings only after every fallible check.
        let storage = core::array::from_fn::<_, SIDES, _>(|side| {
            cells[side].accept_work(held, originals[side])
        });
        let Position::Active(work) = self.position(held) else {
            unreachable!("original prepared operation");
        };
        for (side, storage) in work.iter_mut().zip(storage) {
            side.storage = Some(storage);
        }
        Ok(())
    }

    pub(super) fn claim(
        &'static self,
        accesses: [AccessId; SIDES],
    ) -> Result<Option<[RetainedBytes; SIDES]>, Error> {
        self.position.acquire(|position| {
            if let Some(receipt) = position.receipt(accesses) {
                return match receipt.outcome {
                    MaintenanceOutcome::Completed => Ok(None),
                    MaintenanceOutcome::Cancelled => Err(Error::Access),
                };
            }
            let work = position.active(accesses)?;
            let mut spans = [const { None }; SIDES];
            for (span, side) in spans.iter_mut().zip(work) {
                let storage = side.storage.as_ref().ok_or(Error::Access)?;
                *span = storage.bytes_in(side.original.slice.range);
                if span.is_none() {
                    return Err(Error::Scope);
                }
            }
            match self.effect.compare_exchange(
                READY,
                EXECUTING,
                Ordering::Acquire,
                Ordering::Acquire,
            ) {
                Ok(_) => Ok(Some(
                    spans.map(|span| span.expect("validated retained span")),
                )),
                Err(COMPLETED) => Ok(None),
                Err(EXECUTING) => Err(TurnAcquireError::Busy.into()),
                Err(_) => unreachable!("original effect state"),
            }
        })?
    }

    pub(super) fn complete(&self) {
        // Once published, settlement can reclaim the mappings immediately.
        // The executor must not touch either original after this point.
        self.effect.store(COMPLETED, Ordering::Release);
    }

    pub(super) fn settle(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellRef; SIDES],
        accesses: [AccessId; SIDES],
        receiver: MaintenanceReceiver,
        cancel: bool,
    ) -> Result<(), Error> {
        let outcome = MaintenanceOutcome::settlement(cancel);
        let position = self.position(held);
        if let Some(receipt) = position.receipt(accesses) {
            return if receipt.outcome == outcome {
                Ok(())
            } else {
                Err(Error::Access)
            };
        }
        let work = position.active(accesses)?;
        if work.iter().any(|side| side.storage.is_some() == cancel)
            || (!cancel && self.effect.load(Ordering::Acquire) != COMPLETED)
        {
            return Err(Error::Access);
        }
        let originals = work.each_ref().map(|side| side.original);
        for (cell, original) in cells.into_iter().zip(originals) {
            cell.check_settlement(held, original, receiver, cancel)?;
        }
        let Position::Active(work) = mem::replace(
            self.position(held),
            Position::Settled(Receipt { originals, outcome }),
        ) else {
            unreachable!("original settled operation");
        };
        for (cell, side) in cells.into_iter().zip(work) {
            cell.settle_work(held, side);
        }
        Ok(())
    }
}

/// An explicitly supplied resident receiver for one maintenance clear.
/// Active ownership and one unacknowledged result remain at this position.
pub struct MaintenanceAccess(Resident<1>);

impl MaintenanceAccess {
    pub const fn new() -> Self {
        Self(Resident::new())
    }

    pub(in crate::basis) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        self.0.plan(plan);
    }

    pub fn observe(&self) -> Result<Option<AccessId>, Error> {
        Ok(self.0.observe()?.map(|[access]| access))
    }

    pub fn receipt(&self, access: AccessId) -> Result<Option<MaintenanceOutcome>, Error> {
        self.0.receipt([access])
    }

    pub fn acknowledge(&self, access: AccessId) -> Result<(), Error> {
        self.0.acknowledge([access])
    }

    pub(in crate::basis) fn slice(&self, access: AccessId) -> Result<ObservedSlice, Error> {
        Ok(self.0.slices([access])?[0])
    }

    pub(in crate::basis) fn replay(
        &self,
        at: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        cancel: bool,
    ) -> Result<bool, Error> {
        self.0.replay([access], cancel, |[slice]| {
            slice.held == at && slice.round == id
        })
    }

    /// Execute the accepted clear outside all ordinary Turns. The resident
    /// receiver still owns the actual retained mapping while bytes are written.
    ///
    /// # Safety
    /// Preserve the admitted local coherent-RAM exclusion and original
    /// mapping. No conflicting software or hardware access may resume.
    pub unsafe fn clear(&'static self, access: AccessId) -> Result<(), Error> {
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

fn check_authority(
    held: &mut TurnAccess<'_>,
    cell: CellRef,
    slice: ObservedSlice,
    rights: Rights,
) -> Result<(), Error> {
    let source = held
        .access(&slice.authority.0)
        .expect("original Cell authority");
    let original = CellConstruction::original(source, cell.id())?;
    let permit = original.holding.resolve()?;
    if !ptr::eq(original.cell.slot(), cell.slot())
        || permit.cell != cell.id()
        || permit.role != Role::Ordinary
        || !permit.range.covers(slice.range)
        || !permit.rights.covers(rights)
    {
        return Err(Error::Scope);
    }
    Ok(())
}

fn check_record(
    state: &mut State,
    original: Original,
    receiver: MaintenanceReceiver,
    expected: AccessPhase,
) -> Result<(), Error> {
    let store = state.accesses.ordinary()?;
    let exception = store.exception.as_ref().ok_or(Error::Scope)?;
    let record = &exception.record;
    if record.id != original.access || exception.receiver != receiver {
        return Err(Error::Scope);
    }
    if store.active != 0
        || !matches!(record.state, AccessState::Maintenance { round, phase, source }
            if round == original.slice.round && phase == expected && ptr::eq(source, original.slice.authority))
        || record.range != original.slice.range
        || record.rights != original.rights
    {
        return Err(Error::Access);
    }
    Ok(())
}

fn check_mode(state: &State, rights: Rights) -> Result<(), Error> {
    let cell = state.cell.as_ref().expect("live Cell");
    let super::Admission::Maintaining(maintenance) = cell.admission else {
        unreachable!("validated maintenance round");
    };
    if !matches!(rights, Rights::READ | Rights::WRITE)
        || (rights == Rights::WRITE && maintenance.mode != MaintenanceMode::ReadWrite)
        || !matches!(cell.storage, Storage::Retained(_))
    {
        return Err(Error::Access);
    }
    Ok(())
}

impl CellRef {
    pub(super) fn plan_access(
        self,
        held: &mut TurnAccess<'_>,
        slice: ObservedSlice,
        control: MaintenanceControl,
        rights: Rights,
    ) -> Result<Plan, Error> {
        if slice.control != control.reference()
            || !full_range(self.physical()).covers(slice.range)
            || slice.range.length().get() > MAX_BYTES
        {
            return Err(Error::Scope);
        }
        self.check_maintenance_control(held, slice.held, slice.round, control)?;
        check_authority(held, self, slice, rights)?;
        let state = self.maintained(held, slice.held, slice.round)?;
        if phase(state) != (MaintenancePhase::Quiescent { after: slice.after })
            || !state.accesses.is_empty()
        {
            return Err(Error::Access);
        }
        check_mode(state, rights)?;
        let store = state.accesses.ordinary()?;
        let generation = Generation::next(store.exception_generation).ok_or(Error::Exhausted)?;
        let slot = Slot::new(store.entries.capacity()).expect("prepaid exception position");
        Ok(Plan(Original {
            slice,
            rights,
            access: AccessId(Key::new(self.id(), slot, generation)),
        }))
    }

    /// The unchanged joint Turn covers both the Cell and its actual
    /// permanent receiver. No operation that can fail remains.
    pub(super) fn publish_access(
        self,
        held: &mut TurnAccess<'_>,
        plan: Plan,
        receiver: MaintenanceReceiver,
    ) -> Work {
        let original = plan.0;
        let state = self
            .maintained(held, original.slice.held, original.slice.round)
            .expect("preflighted round");
        let store = state.accesses.ordinary().expect("preflighted AccessStore");
        assert!(store.exception.is_none());
        let (record, access) = AccessRecord::prepare(
            original.access,
            original.slice.range,
            original.rights,
            AccessState::Maintenance {
                round: original.slice.round,
                phase: AccessPhase::Prepared,
                source: original.slice.authority,
            },
        );
        store.exception_generation = Some(original.access.0.generation());
        store.exception = Some(Exception { record, receiver });
        set_phase(
            state,
            MaintenancePhase::Accessing {
                access: original.access,
            },
        );
        Work {
            original,
            access,
            storage: None,
        }
    }

    fn check_acceptance(
        self,
        held: &mut TurnAccess<'_>,
        original: Original,
        control: MaintenanceControl,
        receiver: MaintenanceReceiver,
    ) -> Result<(), Error> {
        if original.slice.control != control.reference() {
            return Err(Error::Scope);
        }
        self.check_maintenance_control(held, original.slice.held, original.slice.round, control)?;
        check_authority(held, self, original.slice, original.rights)?;
        let state = self.maintained(held, original.slice.held, original.slice.round)?;
        if phase(state)
            != (MaintenancePhase::Accessing {
                access: original.access,
            })
        {
            return Err(Error::Access);
        }
        check_record(state, original, receiver, AccessPhase::Prepared)?;
        check_mode(state, original.rights)
    }

    fn accept_work(self, held: &mut TurnAccess<'_>, original: Original) -> RetainedRange<'static> {
        let state = self
            .maintained(held, original.slice.held, original.slice.round)
            .expect("preflighted round");
        let record = &mut state
            .accesses
            .ordinary()
            .expect("ordinary Cell")
            .exception
            .as_mut()
            .expect("original preparation")
            .record;
        let AccessState::Maintenance { phase, .. } = &mut record.state else {
            unreachable!("preflighted maintenance access");
        };
        *phase = AccessPhase::Accepted;
        let cell = state.cell.as_mut().expect("live Cell");
        let Storage::Retained(storage) =
            mem::replace(&mut cell.storage, Storage::Maintaining(original.access))
        else {
            unreachable!("preflighted retained mapping");
        };
        storage
    }

    fn check_settlement(
        self,
        held: &mut TurnAccess<'_>,
        original: Original,
        receiver: MaintenanceReceiver,
        cancel: bool,
    ) -> Result<(), Error> {
        let state = self.maintained(held, original.slice.held, original.slice.round)?;
        let access = original.access;
        if phase(state) != (MaintenancePhase::Accessing { access }) {
            return Err(Error::Access);
        }
        let cell = state.cell.as_ref().expect("live Cell");
        let expected = match (cancel, &cell.storage) {
            (true, Storage::Retained(_)) => AccessPhase::Prepared,
            (false, Storage::Maintaining(id)) if *id == access => AccessPhase::Accepted,
            _ => return Err(Error::Access),
        };
        check_record(state, original, receiver, expected)
    }

    fn settle_work(self, held: &mut TurnAccess<'_>, work: Work) {
        let state = self
            .maintained(held, work.original.slice.held, work.original.slice.round)
            .expect("preflighted round");
        let access = work.access.id;
        if let Some(storage) = work.storage {
            state.cell.as_mut().expect("live Cell").storage = Storage::Retained(storage);
        }
        let store = state.accesses.ordinary().expect("ordinary Cell");
        store.exception = None;
        set_phase(
            state,
            MaintenancePhase::Synchronizing {
                after: Some(access),
            },
        );
    }

    pub(in crate::basis) fn maintenance_receiver(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        access: AccessId,
    ) -> Result<MaintenanceReceiver, Error> {
        let state = self.maintained(held, at, id)?;
        if phase(state) != (MaintenancePhase::Accessing { access }) {
            return Err(Error::Scope);
        }
        let exception = state
            .accesses
            .ordinary()?
            .exception
            .as_ref()
            .filter(|exception| exception.record.id == access)
            .ok_or(Error::Scope)?;
        Ok(exception.receiver)
    }

    pub(in crate::basis) fn prepare_zero(
        self,
        held: &mut TurnAccess<'_>,
        slice: ObservedSlice,
        control: MaintenanceControl,
        receiver: &'static MaintenanceAccess,
    ) -> Result<AccessId, Error> {
        receiver.0.check_empty(held)?;
        let plan = self.plan_access(held, slice, control, Rights::WRITE)?;
        let work = self.publish_access(held, plan, MaintenanceReceiver::Zero(receiver));
        Ok(receiver.0.publish(held, [work])[0])
    }

    pub(in crate::basis) fn accept_zero(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        control: MaintenanceControl,
        receiver: &'static MaintenanceAccess,
    ) -> Result<(), Error> {
        let original = receiver.0.position(held).active([access])?[0].original;
        if original.slice.held != at || original.slice.round != id {
            return Err(Error::Scope);
        }
        receiver.0.accept(
            held,
            [self],
            [access],
            [control],
            MaintenanceReceiver::Zero(receiver),
        )
    }

    pub(in crate::basis) fn settle_zero(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &'static MaintenanceAccess,
        cancel: bool,
    ) -> Result<(), Error> {
        let [original] = receiver.0.position(held).originals([access])?;
        if original.slice.held != at || original.slice.round != id {
            return Err(Error::Scope);
        }
        receiver.0.settle(
            held,
            [self],
            [access],
            MaintenanceReceiver::Zero(receiver),
            cancel,
        )
    }
}
