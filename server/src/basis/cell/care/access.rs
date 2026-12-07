//! Linear byte access to maintained Cells, transferred as a checked batch.

use core::{marker::PhantomData, mem, ptr};

use limen_treaty::model::ByteRange;

use super::{CareId, CareMode, ControlRef, MaintenancePhase, phase, set_progress};
use crate::{
    basis::cell::{
        AccessPhase, CellPermit, CellRef, Error, Generation, Key, OrdinaryMaterial, OrdinarySlot,
        Rights, Slot, TurnAccess, Use, UseId, UseRecord, UseRequest, full_range,
    },
    basis::pend::{HoldingAccess, PreparedUse, RegisteredUse, Registration},
    metal::memory::access::treaty::ram::{RetainedBytes, RetainedRange},
};

const MAX_BYTES: u64 = 4096;

/// Identity of the actual resident destination. The original Cell, round
/// and access generation distinguish different uses of the same position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReceiverId(usize);

impl ReceiverId {
    pub(in crate::basis) fn of<T>(receiver: &'static T) -> Self {
        assert_ne!(core::mem::size_of::<T>(), 0);
        Self(ptr::from_ref(receiver).addr())
    }
}

pub(in crate::basis::cell) struct Exception {
    record: UseRecord<HoldingAccess<CellPermit>>,
    receiver: ReceiverId,
}

impl Exception {
    pub(super) fn id(&self) -> UseId {
        self.record.id
    }
}

#[derive(Default)]
pub(in crate::basis::cell) struct ExceptionSlot {
    generation: Option<Generation>,
    record: Option<Exception>,
}

impl ExceptionSlot {
    pub(in crate::basis::cell) fn current(&self) -> Option<&Exception> {
        self.record.as_ref()
    }

    pub(super) fn next(&self) -> Result<Generation, Error> {
        if self.record.is_some() {
            return Err(Error::Access);
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }

    fn publish(&mut self, exception: Exception) {
        let generation = exception.id().0.generation();
        assert_eq!(self.next(), Ok(generation));
        self.generation = Some(generation);
        self.record = Some(exception);
    }

    fn original(&self, id: UseId, receiver: ReceiverId) -> Result<&Exception, Error> {
        self.current()
            .filter(|original| original.id() == id && original.receiver == receiver)
            .ok_or(Error::Scope)
    }

    fn settle(&mut self, id: UseId, receiver: ReceiverId) {
        self.original(id, receiver)
            .expect("preflighted maintenance access");
        self.record = None;
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct AccessSpec {
    pub round: CareId,
    pub after: Option<UseId>,
    pub control: ControlRef,
    pub authority: HoldingAccess<CellPermit>,
    pub range: ByteRange,
}

/// A non-authorizing observation of the exact registered use.
#[derive(Clone, Copy)]
struct Check {
    spec: AccessSpec,
    rights: Rights,
    id: UseId,
    receiver: ReceiverId,
}

/// The next exception in the uninterrupted joint Turn.
pub(in crate::basis) struct Plan<'held> {
    check: Check,
    turn: PhantomData<fn(&'held ()) -> &'held ()>,
}

/// The Cell still holds the retained mapping in this stage.
pub(in crate::basis) struct IssuedUse {
    spec: AccessSpec,
    rights: Rights,
    receiver: ReceiverId,
    access: Use,
}

/// The original receiver now holds the actual mapping.
pub(in crate::basis) struct AdoptedUse {
    prepared: IssuedUse,
    storage: RetainedRange<'static>,
    registration: RegisteredUse,
}

impl IssuedUse {
    pub(in crate::basis) fn id(&self) -> UseId {
        self.access.id
    }

    fn check(&self) -> Check {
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

    pub(in crate::basis) fn round(&self) -> CareId {
        self.spec.round
    }
}

impl AdoptedUse {
    pub(in crate::basis) fn id(&self) -> UseId {
        self.prepared.id()
    }

    fn check(&self) -> Check {
        self.prepared.check()
    }

    pub(in crate::basis) fn spec(&self) -> AccessSpec {
        self.prepared.spec()
    }

    pub(in crate::basis) fn round(&self) -> CareId {
        self.prepared.round()
    }

    pub(in crate::basis) fn registration(&self) -> Registration {
        self.registration.locator()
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
    receiver: ReceiverId,
) -> Result<(), Error> {
    spec.authority.check_access(
        held,
        cell.id(),
        cell.slot(),
        spec.range,
        UseRequest::for_maintenance(spec.round, receiver, rights),
    )
}

fn check_record(
    state: &mut OrdinarySlot,
    Check {
        spec,
        rights,
        id,
        receiver,
    }: Check,
) -> Result<(), Error> {
    let store = &state.accesses;
    let exception = store.exception.original(id, receiver)?;
    let record = &exception.record;
    if record.state != spec.authority || record.range != spec.range || record.rights != rights {
        return Err(Error::Access);
    }
    Ok(())
}

fn check_mode(state: &OrdinarySlot, rights: Rights) -> Result<(), Error> {
    let cell = state.record().expect("live Cell");
    let super::Admission::Maintaining(maintenance) = cell.admission else {
        unreachable!("validated maintenance round");
    };
    if !matches!(rights, Rights::READ | Rights::WRITE)
        || (rights == Rights::WRITE && maintenance.mode != CareMode::ReadWrite)
        || !matches!(cell.storage, OrdinaryMaterial::Retained(_))
    {
        return Err(Error::Access);
    }
    Ok(())
}

/// Project the one exception from the actual material owner, not from a
/// second progress field. Returning a mapping is a different event from
/// publishing that its byte effect has completed.
#[derive(Clone, Copy, Eq, PartialEq)]
enum CareUse {
    Issued(UseId),
    Adopted(UseId),
}

fn care_use(state: &OrdinarySlot) -> Result<Option<CareUse>, Error> {
    let cell = state.record()?;
    let Some(exception) = state.accesses.exception.current() else {
        return match cell.storage {
            OrdinaryMaterial::Retained(_) => Ok(None),
            OrdinaryMaterial::WithMaintenanceReceiver => Err(Error::Access),
        };
    };
    let super::Admission::Maintaining(maintenance) = cell.admission else {
        return Err(Error::Access);
    };
    if !matches!(maintenance.progress, super::RoundProgress::Quiescent { .. })
        || !state.accesses.ordinary_empty()
    {
        return Err(Error::Access);
    }
    Ok(Some(match cell.storage {
        OrdinaryMaterial::Retained(_) => CareUse::Issued(exception.id()),
        OrdinaryMaterial::WithMaintenanceReceiver => CareUse::Adopted(exception.id()),
    }))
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
        check_authority(held, self, spec, rights, receiver)?;
        let state = self.maintained(held, spec.round)?;
        if phase(state) != (MaintenancePhase::Quiescent { after: spec.after })
            || care_use(state)?.is_some()
            || !state.accesses.ordinary_empty()
        {
            return Err(Error::Access);
        }
        check_mode(state, rights)?;
        let store = &state.accesses;
        let generation = store.exception.next()?;
        let slot = Slot::new(store.capacity()).expect("prepaid exception position");
        Ok(Plan {
            check: Check {
                spec,
                rights,
                id: UseId(Key::new(self.id(), slot, generation)),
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
    ) -> IssuedUse {
        let Check {
            spec,
            rights,
            id,
            receiver,
        } = plan.check;
        let state = self
            .maintained(held, spec.round)
            .expect("preflighted round");
        let store = &mut state.accesses;
        let (record, access) = UseRecord::prepare(id, spec.range, rights, spec.authority);
        store.exception.publish(Exception { record, receiver });
        IssuedUse {
            spec,
            rights,
            receiver,
            access,
        }
    }

    fn check_acceptance(self, held: &mut TurnAccess<'_>, access: Check) -> Result<(), Error> {
        let spec = access.spec;
        self.check_maintenance_control(held, spec.round, spec.control)?;
        check_authority(held, self, spec, access.rights, access.receiver)?;
        let state = self.maintained(held, spec.round)?;
        if care_use(state)? != Some(CareUse::Issued(access.id)) {
            return Err(Error::Access);
        }
        check_record(state, access)?;
        check_mode(state, access.rights)
    }

    /// Move the original material after all sides are checked in this Turn.
    fn accept_work(
        self,
        held: &mut TurnAccess<'_>,
        prepared: IssuedUse,
        registration: RegisteredUse,
    ) -> AdoptedUse {
        let state = self
            .maintained(held, prepared.spec().round)
            .expect("preflighted round");
        let cell = state.record_mut().expect("live Cell");
        let OrdinaryMaterial::Retained(storage) =
            mem::replace(&mut cell.storage, OrdinaryMaterial::WithMaintenanceReceiver)
        else {
            unreachable!("preflighted retained mapping");
        };
        AdoptedUse {
            prepared,
            storage,
            registration,
        }
    }

    fn check_settlement(
        self,
        held: &mut TurnAccess<'_>,
        access: Check,
        expected: AccessPhase,
    ) -> Result<(), Error> {
        let state = self.maintained(held, access.spec.round)?;
        let expected = match expected {
            AccessPhase::Prepared => CareUse::Issued(access.id),
            AccessPhase::Accepted => CareUse::Adopted(access.id),
        };
        if care_use(state)? != Some(expected) {
            return Err(Error::Access);
        }
        check_record(state, access)
    }

    fn check_cancellation(self, held: &mut TurnAccess<'_>, access: Check) -> Result<(), Error> {
        self.check_settlement(held, access, AccessPhase::Prepared)
    }

    fn check_finish(self, held: &mut TurnAccess<'_>, access: Check) -> Result<(), Error> {
        self.check_settlement(held, access, AccessPhase::Accepted)
    }

    fn cancel_access(self, held: &mut TurnAccess<'_>, access: IssuedUse) {
        self.settle(held, access, None);
    }

    /// # Safety
    /// The receiver observed actual completion and all relevant Cells
    /// were preflighted in this same Turn. No effect still uses the mapping.
    unsafe fn finish_access(self, held: &mut TurnAccess<'_>, access: AdoptedUse) {
        let registration = access.registration();
        self.settle(held, access.prepared, Some(access.storage));
        registration
            .unregister(held)
            .expect("original maintenance physical registration");
    }

    fn settle(
        self,
        held: &mut TurnAccess<'_>,
        access: IssuedUse,
        storage: Option<RetainedRange<'static>>,
    ) {
        let state = self
            .maintained(held, access.spec().round)
            .expect("preflighted round");
        if let Some(storage) = storage {
            state.record_mut().expect("live Cell").storage = OrdinaryMaterial::Retained(storage);
        }
        state
            .accesses
            .exception
            .settle(access.id(), access.receiver);
        set_progress(
            state,
            super::RoundProgress::Synchronizing {
                after: Some(access.id()),
            },
        );
    }

    pub(in crate::basis) fn check_maintenance_receiver(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        access: UseId,
        receiver: ReceiverId,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        if !matches!(
            care_use(state)?,
            Some(CareUse::Issued(id) | CareUse::Adopted(id)) if id == access
        ) {
            return Err(Error::Scope);
        }
        state.accesses.exception.original(access, receiver)?;
        Ok(())
    }
}

/// Every side owns a distinct physical instance. Reject aliasing before a
/// batch can consume the first preparation or return the first mapping.
pub(in crate::basis) fn check_distinct<const N: usize>(cells: &[CellRef; N]) -> Result<(), Error> {
    for (index, cell) in cells.iter().enumerate() {
        if cells[..index].iter().any(|prior| {
            ptr::eq(prior.slot(), cell.slot()) || prior.physical().overlaps(cell.physical())
        }) {
            return Err(Error::Scope);
        }
    }
    Ok(())
}

/// Check every exact side before transferring any physical mapping. Rejection
/// returns every original preparation to the caller, still unconsumed.
pub(in crate::basis) fn accept_all<const N: usize>(
    held: &mut TurnAccess<'_>,
    cells: [CellRef; N],
    accesses: [IssuedUse; N],
) -> Result<[AdoptedUse; N], (Error, [IssuedUse; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        let mut uses: [Option<PreparedUse>; N] = [const { None }; N];
        for (index, (cell, access)) in cells.into_iter().zip(&accesses).enumerate() {
            cell.check_acceptance(held, access.check())?;
            uses[index] = Some(
                access
                    .spec
                    .authority
                    .prepare_use(held, access.id().consumer::<AdoptedUse>().0)?,
            );
        }
        PreparedUse::check_group(held, uses.iter().flatten())?;
        Ok(uses)
    })();
    let uses = match checked {
        Ok(uses) => uses,
        Err(error) => return Err((error, accesses)),
    };
    // Each physical grant covers one distinct Cell. The checked positions
    // cannot alias between sides; no rejectable step follows publication.
    let mut accesses = accesses.into_iter();
    let mut uses = uses.into_iter();
    Ok(core::array::from_fn(|index| {
        let registration = uses
            .next()
            .expect("checked original use position")
            .expect("checked physical use")
            .publish(held);
        cells[index].accept_work(
            held,
            accesses.next().expect("checked original side"),
            registration,
        )
    }))
}

/// Cancel all original preparations together. A rejected side leaves every
/// registration and physical mapping in its original owner.
pub(in crate::basis) fn cancel_all<const N: usize>(
    held: &mut TurnAccess<'_>,
    cells: [CellRef; N],
    accesses: [IssuedUse; N],
) -> Result<(), (Error, [IssuedUse; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        for (cell, access) in cells.into_iter().zip(&accesses) {
            cell.check_cancellation(held, access.check())?;
        }
        Ok(())
    })();
    if let Err(error) = checked {
        return Err((error, accesses));
    }
    for (cell, access) in cells.into_iter().zip(accesses) {
        cell.cancel_access(held, access);
    }
    Ok(())
}

/// Return every original mapping only after all sides pass settlement checks.
/// Rejection returns the full accepted custody, without settling either side.
///
/// # Safety
/// The exact original receiver has observed completion of the byte effect.
/// Nothing can access any of these mappings after that completion publication.
pub(in crate::basis) unsafe fn finish_all<const N: usize>(
    held: &mut TurnAccess<'_>,
    cells: [CellRef; N],
    accesses: [AdoptedUse; N],
) -> Result<(), (Error, [AdoptedUse; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        for (cell, access) in cells.into_iter().zip(&accesses) {
            cell.check_finish(held, access.check())?;
            if !access.registration().registered(held)? {
                return Err(Error::Scope);
            }
        }
        Ok(())
    })();
    if let Err(error) = checked {
        return Err((error, accesses));
    }
    for (cell, access) in cells.into_iter().zip(accesses) {
        // Completion covers the entire batch, whose exact registrations were
        // checked above under this uninterrupted Turn.
        unsafe { cell.finish_access(held, access) };
    }
    Ok(())
}
