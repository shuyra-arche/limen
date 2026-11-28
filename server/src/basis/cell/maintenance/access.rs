//! Exact bounded byte access of an original maintained Cell.
//! Zero and two-sided copy share the same exception, storage and settlement.

use core::{mem, ptr};
use limen_treaty::model::ByteRange;

use super::{MaintenanceId, MaintenanceMode, MaintenancePhase, phase, set_phase};
use crate::{
    basis::{
        cell::{
            AccessId, AccessOwner, AccessPhase, AccessRecord, CellAccess, CellConstruction,
            CellRef, Error, Generation, Key, Rights, Role, Slot, State, Storage, TurnAccess,
            full_range,
        },
        flat::HeldAt,
    },
    metal::memory::access::treaty::ram::RetainedRange,
};

const MAX_BYTES: u64 = 4096;

/// An exact stable boundary and independently authorized byte range.
/// This is an input to joint admission, not itself byte authority.
#[derive(Clone, Copy)]
pub struct MaintenanceSlice {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub authority: &'static CellConstruction,
    pub range: ByteRange,
}

pub(super) enum WorkPhase {
    Prepared,
    Accepted {
        storage: RetainedRange<'static>,
        completed: bool,
    },
}

pub(super) struct Work {
    pub(super) slice: MaintenanceSlice,
    access: CellAccess,
    rights: Rights,
    pub(super) phase: WorkPhase,
}

impl Work {
    pub(super) fn id(&self) -> AccessId {
        self.access.id
    }
}

/// Preflight of the next actual exception identity. This is not a second
/// CellAccess; the unchanged joint Turn must cover publish_access.
pub(super) struct Plan {
    slice: MaintenanceSlice,
    rights: Rights,
    id: AccessId,
}

/// The actual exclusive resident receiver for one maintenance zero.
/// Losing it does not reopen the Cell, release the access or refund RAM.
#[must_use]
pub struct MaintenanceAccess(Option<Work>);

impl MaintenanceAccess {
    pub const fn new() -> Self {
        Self(None)
    }

    pub fn observe(&self) -> Option<AccessId> {
        self.0.as_ref().map(Work::id)
    }

    pub(in crate::basis) fn authority(
        &self,
        access: AccessId,
    ) -> Result<&'static CellConstruction, Error> {
        Ok(self.original(access)?.slice.authority)
    }

    fn original(&self, access: AccessId) -> Result<&Work, Error> {
        self.0
            .as_ref()
            .filter(|work| work.id() == access)
            .ok_or(Error::Scope)
    }

    /// Execute the already accepted zero on its actual retained RAM.
    /// No ordinary Turn or exposed byte reference crosses this operation.
    /// Replay of a completed step does not write again.
    ///
    /// # Safety
    /// Preserve the admitted local coherent-RAM exclusion and original
    /// mapping. No conflicting software or hardware access may resume.
    pub unsafe fn clear(&mut self, access: AccessId) -> Result<(), Error> {
        let work = self
            .0
            .as_mut()
            .filter(|work| work.id() == access)
            .ok_or(Error::Scope)?;
        let WorkPhase::Accepted { storage, completed } = &mut work.phase else {
            return Err(Error::Access);
        };
        if !*completed {
            unsafe { storage.clear_range(work.slice.range) };
            *completed = true;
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
    slice: MaintenanceSlice,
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

fn check_record(state: &mut State, work: &Work, expected: AccessPhase) -> Result<(), Error> {
    let store = state.accesses.ordinary()?;
    let record = store.exception.as_ref().ok_or(Error::Scope)?;
    record.check(&work.access)?;
    if store.active != 0
        || record.owner != AccessOwner::Maintenance(work.slice.round)
        || record.phase != expected
        || record.range != work.slice.range
        || record.rights != work.rights
        || record.authority != Some(ptr::from_ref(work.slice.authority).addr())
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
        slice: MaintenanceSlice,
        rights: Rights,
    ) -> Result<Plan, Error> {
        if !full_range(self.physical()).covers(slice.range)
            || slice.range.length().get() > MAX_BYTES
        {
            return Err(Error::Scope);
        }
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
        Ok(Plan {
            slice,
            rights,
            id: AccessId(Key::new(self.id(), slot, generation)),
        })
    }

    /// All fallible checks have completed in the same unchanged joint
    /// protection. Publish the exact original record and linear token.
    pub(super) fn publish_access(self, held: &mut TurnAccess<'_>, plan: Plan) -> Work {
        let Plan { slice, rights, id } = plan;
        let state = self
            .maintained(held, slice.held, slice.round)
            .expect("preflighted round");
        let store = state.accesses.ordinary().expect("preflighted AccessStore");
        assert!(store.exception.is_none());
        let (mut record, access) = AccessRecord::prepare(
            id,
            slice.range,
            rights,
            AccessOwner::Maintenance(slice.round),
        );
        record.authority = Some(ptr::from_ref(slice.authority).addr());
        store.exception_generation = Some(id.0.generation());
        store.exception = Some(record);
        set_phase(state, MaintenancePhase::Accessing { access: id });
        Work {
            slice,
            access,
            rights,
            phase: WorkPhase::Prepared,
        }
    }

    pub(super) fn check_acceptance(
        self,
        held: &mut TurnAccess<'_>,
        work: &Work,
    ) -> Result<(), Error> {
        if !matches!(work.phase, WorkPhase::Prepared) {
            return Err(Error::Scope);
        }
        check_authority(held, self, work.slice, work.rights)?;
        let state = self.maintained(held, work.slice.held, work.slice.round)?;
        if phase(state) != (MaintenancePhase::Accessing { access: work.id() }) {
            return Err(Error::Access);
        }
        check_record(state, work, AccessPhase::Prepared)?;
        check_mode(state, work.rights)
    }

    pub(super) fn accept_work(self, held: &mut TurnAccess<'_>, work: &mut Work) {
        let state = self
            .maintained(held, work.slice.held, work.slice.round)
            .expect("preflighted round");
        let record = state
            .accesses
            .ordinary()
            .expect("ordinary Cell")
            .exception
            .as_mut()
            .expect("original preparation");
        record
            .accept(
                &work.access,
                work.slice.range,
                work.rights,
                AccessOwner::Maintenance(work.slice.round),
            )
            .expect("preflighted maintenance acceptance");
        let cell = state.cell.as_mut().expect("live Cell");
        let Storage::Retained(storage) =
            mem::replace(&mut cell.storage, Storage::Maintaining(work.id()))
        else {
            unreachable!("preflighted retained mapping");
        };
        work.phase = WorkPhase::Accepted {
            storage,
            completed: false,
        };
    }

    pub(super) fn check_settlement(
        self,
        held: &mut TurnAccess<'_>,
        work: &Work,
        cancel: bool,
    ) -> Result<(), Error> {
        let state = self.maintained(held, work.slice.held, work.slice.round)?;
        let access = work.id();
        if phase(state) != (MaintenancePhase::Accessing { access }) {
            return Err(Error::Access);
        }
        let cell = state.cell.as_ref().expect("live Cell");
        let expected = match (&work.phase, cancel, &cell.storage) {
            (WorkPhase::Prepared, true, Storage::Retained(_)) => AccessPhase::Prepared,
            (
                WorkPhase::Accepted {
                    completed: true, ..
                },
                false,
                Storage::Maintaining(original),
            ) if *original == access => AccessPhase::Accepted,
            _ => return Err(Error::Access),
        };
        check_record(state, work, expected)
    }

    pub(super) fn settle_work(self, held: &mut TurnAccess<'_>, work: Work) {
        let state = self
            .maintained(held, work.slice.held, work.slice.round)
            .expect("preflighted round");
        let access = work.id();
        if let WorkPhase::Accepted { storage, .. } = work.phase {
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

    pub(in crate::basis) fn prepare_zero(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        authority: &'static CellConstruction,
        range: ByteRange,
        receiver: &mut MaintenanceAccess,
    ) -> Result<AccessId, Error> {
        if receiver.0.is_some() {
            return Err(Error::Occupied);
        }
        let plan = self.plan_access(
            held,
            MaintenanceSlice {
                held: at,
                round: id,
                after,
                authority,
                range,
            },
            Rights::WRITE,
        )?;
        let work = self.publish_access(held, plan);
        let access = work.id();
        receiver.0 = Some(work);
        Ok(access)
    }

    pub(in crate::basis) fn accept_zero(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &mut MaintenanceAccess,
    ) -> Result<(), Error> {
        let work = receiver.original(access)?;
        if work.slice.held != at || work.slice.round != id {
            return Err(Error::Scope);
        }
        self.check_acceptance(held, work)?;
        self.accept_work(held, receiver.0.as_mut().expect("original work"));
        Ok(())
    }

    pub(in crate::basis) fn settle_zero(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        access: AccessId,
        receiver: &mut MaintenanceAccess,
        cancel: bool,
    ) -> Result<(), Error> {
        let work = receiver.original(access)?;
        if work.slice.held != at || work.slice.round != id {
            return Err(Error::Scope);
        }
        self.check_settlement(held, work, cancel)?;
        self.settle_work(held, receiver.0.take().expect("original settled work"));
        Ok(())
    }
}
