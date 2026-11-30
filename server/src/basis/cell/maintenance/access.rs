//! Single-sided, linear byte access to an original maintained Cell.

use core::{marker::PhantomData, mem, ptr};

use limen_treaty::model::ByteRange;

use super::{ControlRef, MaintenanceId, MaintenanceMode, MaintenancePhase, phase, set_phase};
use crate::{
    basis::cell::{
        AccessId, AccessPhase, AccessRecord, AccessState, CellAccess, CellConstruction, CellRef,
        Error, Generation, Key, Rights, Role, Slot, State, Storage, TurnAccess, full_range,
    },
    metal::memory::access::treaty::ram::{RetainedBytes, RetainedRange},
};

const MAX_BYTES: u64 = 4096;

/// Identity of the actual resident destination. The original Cell, round
/// and access generation distinguish different uses of the same position.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) struct ReceiverId(usize);

impl ReceiverId {
    pub(in crate::basis) fn of<T>(receiver: &'static T) -> Self {
        assert_ne!(core::mem::size_of::<T>(), 0);
        Self(ptr::from_ref(receiver).addr())
    }
}

pub(in crate::basis::cell) struct Exception {
    record: AccessRecord,
    receiver: ReceiverId,
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct AccessSpec {
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub control: ControlRef,
    pub authority: &'static CellConstruction,
    pub range: ByteRange,
}

/// A non-authorizing observation of the exact registered use.
#[derive(Clone, Copy)]
pub(in crate::basis) struct Check {
    spec: AccessSpec,
    rights: Rights,
    id: AccessId,
    receiver: ReceiverId,
}

/// The next exception in the uninterrupted joint Turn.
pub(in crate::basis) struct Plan<'held> {
    check: Check,
    turn: PhantomData<fn(&'held ()) -> &'held ()>,
}

/// The Cell still holds the retained mapping in this stage.
pub(in crate::basis) struct PreparedAccess {
    spec: AccessSpec,
    rights: Rights,
    receiver: ReceiverId,
    access: CellAccess,
}

/// The original receiver now holds the actual mapping.
pub(in crate::basis) struct AcceptedAccess {
    prepared: PreparedAccess,
    storage: RetainedRange<'static>,
}

impl PreparedAccess {
    pub(in crate::basis) fn id(&self) -> AccessId {
        self.access.id
    }

    pub(in crate::basis) fn check(&self) -> Check {
        Check {
            spec: self.spec,
            rights: self.rights,
            receiver: self.receiver,
            id: self.id(),
        }
    }

    pub(in crate::basis) fn spec(&self) -> AccessSpec {
        self.spec
    }
}

impl AcceptedAccess {
    pub(in crate::basis) fn id(&self) -> AccessId {
        self.prepared.id()
    }

    pub(in crate::basis) fn check(&self) -> Check {
        self.prepared.check()
    }

    pub(in crate::basis) fn spec(&self) -> AccessSpec {
        self.prepared.spec()
    }

    /// A temporary checked byte span. The caller must establish exclusive
    /// execution of the actual effect and retain this accepted access until
    /// it has published completion.
    pub(in crate::basis) fn bytes(&self) -> Option<RetainedBytes> {
        self.storage.bytes_in(self.prepared.spec().range)
    }
}

fn check_authority(
    held: &mut TurnAccess<'_>,
    cell: CellRef,
    spec: AccessSpec,
    rights: Rights,
) -> Result<(), Error> {
    let source = held.access(&spec.authority.0).ok_or(Error::Scope)?;
    let original = CellConstruction::original(source, cell.id())?;
    let permit = original.holding.resolve()?;
    if !ptr::eq(original.cell.slot(), cell.slot())
        || permit.cell != cell.id()
        || permit.role != Role::Ordinary
        || !permit.range.covers(spec.range)
        || !permit.rights.covers(rights)
    {
        return Err(Error::Scope);
    }
    Ok(())
}

fn check_record(
    state: &mut State,
    Check {
        spec,
        rights,
        id,
        receiver,
    }: Check,
    expected: AccessPhase,
) -> Result<(), Error> {
    let store = state.accesses.ordinary()?;
    let exception = store.exception.as_ref().ok_or(Error::Scope)?;
    let record = &exception.record;
    if record.id != id || exception.receiver != receiver {
        return Err(Error::Scope);
    }
    if store.active != 0
        || !matches!(record.state, AccessState::Maintenance { round, phase, source }
            if round == spec.round && phase == expected && ptr::eq(source, spec.authority))
        || record.range != spec.range
        || record.rights != rights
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
    pub(in crate::basis) fn plan_access<'held>(
        self,
        held: &mut TurnAccess<'held>,
        spec: AccessSpec,
        rights: Rights,
        receiver: ReceiverId,
    ) -> Result<Plan<'held>, Error> {
        if !full_range(self.physical()).covers(spec.range) || spec.range.length().get() > MAX_BYTES
        {
            return Err(Error::Scope);
        }
        self.check_maintenance_control(held, spec.round, spec.control)?;
        check_authority(held, self, spec, rights)?;
        let state = self.maintained(held, spec.round)?;
        if phase(state) != (MaintenancePhase::Quiescent { after: spec.after })
            || !state.accesses.is_empty()
        {
            return Err(Error::Access);
        }
        check_mode(state, rights)?;
        let store = state.accesses.ordinary()?;
        let generation = Generation::next(store.exception_generation).ok_or(Error::Exhausted)?;
        let slot = Slot::new(store.entries.capacity()).expect("prepaid exception position");
        Ok(Plan {
            check: Check {
                spec,
                rights,
                id: AccessId(Key::new(self.id(), slot, generation)),
                receiver,
            },
            turn: PhantomData,
        })
    }

    /// Publish a preflighted access in the same joint Turn as the receiver.
    pub(in crate::basis) fn publish_access<'held>(
        self,
        held: &mut TurnAccess<'held>,
        plan: Plan<'held>,
    ) -> PreparedAccess {
        let Check {
            spec,
            rights,
            id,
            receiver,
        } = plan.check;
        let state = self
            .maintained(held, spec.round)
            .expect("preflighted round");
        let store = state.accesses.ordinary().expect("preflighted AccessStore");
        assert!(store.exception.is_none());
        let (record, access) = AccessRecord::prepare(
            id,
            spec.range,
            rights,
            AccessState::Maintenance {
                round: spec.round,
                phase: AccessPhase::Prepared,
                source: spec.authority,
            },
        );
        store.exception_generation = Some(id.0.generation());
        store.exception = Some(Exception { record, receiver });
        set_phase(state, MaintenancePhase::Accessing { access: id });
        PreparedAccess {
            spec,
            rights,
            receiver,
            access,
        }
    }

    pub(in crate::basis) fn check_acceptance(
        self,
        held: &mut TurnAccess<'_>,
        access: Check,
    ) -> Result<(), Error> {
        let spec = access.spec;
        self.check_maintenance_control(held, spec.round, spec.control)?;
        check_authority(held, self, spec, access.rights)?;
        let state = self.maintained(held, spec.round)?;
        if phase(state) != (MaintenancePhase::Accessing { access: access.id }) {
            return Err(Error::Access);
        }
        check_record(state, access, AccessPhase::Prepared)?;
        check_mode(state, access.rights)
    }

    /// Move the original material after all sides are checked in this Turn.
    pub(in crate::basis) fn accept_work(
        self,
        held: &mut TurnAccess<'_>,
        prepared: PreparedAccess,
    ) -> AcceptedAccess {
        let state = self
            .maintained(held, prepared.spec().round)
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
            mem::replace(&mut cell.storage, Storage::Maintaining(prepared.id()))
        else {
            unreachable!("preflighted retained mapping");
        };
        AcceptedAccess { prepared, storage }
    }

    fn check_settlement(
        self,
        held: &mut TurnAccess<'_>,
        access: Check,
        expected: AccessPhase,
    ) -> Result<(), Error> {
        let state = self.maintained(held, access.spec.round)?;
        let id = access.id;
        if phase(state) != (MaintenancePhase::Accessing { access: id }) {
            return Err(Error::Access);
        }
        match (expected, &state.cell.as_ref().expect("live Cell").storage) {
            (AccessPhase::Prepared, Storage::Retained(_)) => {}
            (AccessPhase::Accepted, Storage::Maintaining(original)) if *original == id => {}
            _ => return Err(Error::Access),
        }
        check_record(state, access, expected)
    }

    pub(in crate::basis) fn check_cancellation(
        self,
        held: &mut TurnAccess<'_>,
        access: Check,
    ) -> Result<(), Error> {
        self.check_settlement(held, access, AccessPhase::Prepared)
    }

    pub(in crate::basis) fn check_finish(
        self,
        held: &mut TurnAccess<'_>,
        access: Check,
    ) -> Result<(), Error> {
        self.check_settlement(held, access, AccessPhase::Accepted)
    }

    pub(in crate::basis) fn cancel_access(self, held: &mut TurnAccess<'_>, access: PreparedAccess) {
        self.settle(held, access, None);
    }

    /// # Safety
    /// The receiver observed actual completion and all relevant Cells
    /// were preflighted in this same Turn. No effect still uses the mapping.
    pub(in crate::basis) unsafe fn finish_access(
        self,
        held: &mut TurnAccess<'_>,
        access: AcceptedAccess,
    ) {
        self.settle(held, access.prepared, Some(access.storage));
    }

    fn settle(
        self,
        held: &mut TurnAccess<'_>,
        access: PreparedAccess,
        storage: Option<RetainedRange<'static>>,
    ) {
        let state = self
            .maintained(held, access.spec().round)
            .expect("preflighted round");
        if let Some(storage) = storage {
            state.cell.as_mut().expect("live Cell").storage = Storage::Retained(storage);
        }
        state.accesses.ordinary().expect("ordinary Cell").exception = None;
        set_phase(
            state,
            MaintenancePhase::Synchronizing {
                after: Some(access.id()),
            },
        );
    }

    pub(in crate::basis) fn check_maintenance_receiver(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
        access: AccessId,
        receiver: ReceiverId,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        if phase(state) != (MaintenancePhase::Accessing { access }) {
            return Err(Error::Scope);
        }
        let exception = state
            .accesses
            .ordinary()?
            .exception
            .as_ref()
            .ok_or(Error::Scope)?;
        if exception.receiver != receiver || exception.record.id != access {
            return Err(Error::Scope);
        }
        Ok(())
    }
}
