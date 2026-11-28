//! A bounded zero operation on the original maintenance exception.
//! The ordinary access store cannot issue or consume this credential.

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

enum WorkPhase {
    Prepared,
    Accepted {
        storage: RetainedRange<'static>,
        cleared: bool,
    },
}

struct Work {
    at: HeldAt,
    id: MaintenanceId,
    authority: &'static CellConstruction,
    access: CellAccess,
    range: ByteRange,
    phase: WorkPhase,
}

/// The actual exclusive resident receiver for one maintenance exception.
/// Losing it does not reopen the Cell, release the access or refund RAM.
/// Its owner must retain it through cancellation or completed settlement.
#[must_use]
pub struct MaintenanceAccess(Option<Work>);

impl MaintenanceAccess {
    pub const fn new() -> Self {
        Self(None)
    }

    pub fn observe(&self) -> Option<AccessId> {
        self.0.as_ref().map(|work| work.access.id)
    }

    pub(in crate::basis) fn authority(
        &self,
        access: AccessId,
    ) -> Result<&'static CellConstruction, Error> {
        Ok(self.original(access)?.authority)
    }

    fn original(&self, access: AccessId) -> Result<&Work, Error> {
        self.0
            .as_ref()
            .filter(|work| work.access.id == access)
            .ok_or(Error::Scope)
    }

    /// Execute the already accepted zero on its actual retained RAM.
    /// This is bounded, holds no ordinary Turn and produces no exposed
    /// reference or raw byte authority. Replaying the same completed step
    /// does not write again. Finish must return the original storage.
    ///
    /// # Safety
    /// Preserve the admitted local coherent-RAM exclusion and original
    /// mapping through this operation. No other software or hardware may
    /// access that storage until the original exception settles.
    pub unsafe fn clear(&mut self, access: AccessId) -> Result<(), Error> {
        let work = self
            .0
            .as_mut()
            .filter(|work| work.access.id == access)
            .ok_or(Error::Scope)?;
        let WorkPhase::Accepted { storage, cleared } = &mut work.phase else {
            return Err(Error::Access);
        };
        if !*cleared {
            unsafe { storage.clear_range(work.range) };
            *cleared = true;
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
    authority: &CellConstruction,
    held: &mut TurnAccess<'_>,
    cell: CellRef,
    range: ByteRange,
) -> Result<(), Error> {
    let source = held.access(&authority.0).expect("original Cell authority");
    let original = CellConstruction::original(source, cell.id())?;
    let permit = original.holding.resolve()?;
    if !ptr::eq(original.cell.slot(), cell.slot())
        || permit.cell != cell.id()
        || permit.role != Role::Ordinary
        || !permit.range.covers(range)
        || !permit.rights.covers(Rights::WRITE)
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
        || record.owner != AccessOwner::Maintenance(work.id)
        || record.phase != expected
        || record.range != work.range
        || record.rights != Rights::WRITE
        || record.authority != Some(ptr::from_ref(work.authority).addr())
    {
        return Err(Error::Access);
    }
    Ok(())
}

impl CellRef {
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
        if !full_range(self.physical()).covers(range) || range.length().get() > MAX_BYTES {
            return Err(Error::Scope);
        }
        check_authority(authority, held, self, range)?;
        let state = self.maintained(held, at, id)?;
        if phase(state) != (MaintenancePhase::Quiescent { after }) || !state.accesses.is_empty() {
            return Err(Error::Access);
        }
        let cell = state.cell.as_ref().expect("live Cell");
        let super::Admission::Maintaining(maintenance) = cell.admission else {
            unreachable!("validated round");
        };
        if maintenance.mode != MaintenanceMode::ReadWrite
            || !matches!(cell.storage, Storage::Retained(_))
        {
            return Err(Error::Access);
        }
        let store = state.accesses.ordinary()?;
        let generation = Generation::next(store.exception_generation).ok_or(Error::Exhausted)?;
        let slot = Slot::new(store.entries.capacity()).expect("prepaid exception position");
        let id_access = AccessId(Key::new(self.id(), slot, generation));
        let (mut record, access) = AccessRecord::prepare(
            id_access,
            range,
            Rights::WRITE,
            AccessOwner::Maintenance(id),
        );
        record.authority = Some(ptr::from_ref(authority).addr());
        store.exception_generation = Some(generation);
        store.exception = Some(record);
        set_phase(state, MaintenancePhase::Accessing { access: id_access });
        receiver.0 = Some(Work {
            at,
            id,
            authority,
            access,
            range,
            phase: WorkPhase::Prepared,
        });
        Ok(id_access)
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
        if work.at != at || work.id != id || !matches!(work.phase, WorkPhase::Prepared) {
            return Err(Error::Scope);
        }
        check_authority(work.authority, held, self, work.range)?;
        let state = self.maintained(held, at, id)?;
        if phase(state) != (MaintenancePhase::Accessing { access }) {
            return Err(Error::Access);
        }
        check_record(state, work, AccessPhase::Prepared)?;
        let cell = state.cell.as_ref().expect("live Cell");
        let super::Admission::Maintaining(maintenance) = cell.admission else {
            unreachable!("validated round");
        };
        if maintenance.mode != MaintenanceMode::ReadWrite
            || !matches!(cell.storage, Storage::Retained(_))
        {
            return Err(Error::Access);
        }

        // All validation precedes moving the original retained storage.
        // The Cell holds its original allocation and exact exclusion gate;
        // the exclusive receiver owns the working mapping until finish.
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
                work.range,
                Rights::WRITE,
                AccessOwner::Maintenance(id),
            )
            .expect("preflighted maintenance acceptance");
        let cell = state.cell.as_mut().expect("live Cell");
        let Storage::Retained(storage) =
            mem::replace(&mut cell.storage, Storage::Maintaining(access))
        else {
            unreachable!("preflighted retained mapping");
        };
        receiver.0.as_mut().expect("original work").phase = WorkPhase::Accepted {
            storage,
            cleared: false,
        };
        Ok(())
    }

    /// Settle an original canceled preparation or completed byte effect.
    /// A failed finish retains the exact receiver and native exclusion.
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
        if work.at != at || work.id != id {
            return Err(Error::Scope);
        }
        let state = self.maintained(held, at, id)?;
        if phase(state) != (MaintenancePhase::Accessing { access }) {
            return Err(Error::Access);
        }
        let cell = state.cell.as_ref().expect("live Cell");
        let expected = match (&work.phase, cancel, &cell.storage) {
            (WorkPhase::Prepared, true, Storage::Retained(_)) => AccessPhase::Prepared,
            (WorkPhase::Accepted { cleared: true, .. }, false, Storage::Maintaining(original))
                if *original == access =>
            {
                AccessPhase::Accepted
            }
            _ => return Err(Error::Access),
        };
        check_record(state, work, expected)?;

        // End the original receiver and record together. No fallible
        // operation follows, and no old Quiescent boundary is reused.
        let work = receiver.0.take().expect("original settled work");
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
        Ok(())
    }
}
