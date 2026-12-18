//! Linear byte access to maintained Cells, transferred as a checked batch.

use crate::basis::pend::HoldingIdentity;
use crate::utils::sync::treaty::TurnScope;
use core::{mem, ptr};

use metal::model::ByteRange;

use super::{CareId, CareMode, CarePhase, GeneralUses, Maintained, RoundProgress};
use {
    crate::basis::{
        cell::{
            CellId, CellLocator, CellPermit, Error, GeneralMaterial, Generation, Key, Rights, Slot,
            TurnAccess, UseId, UsePhase, UseRequest, full_range,
        },
        pend::{HoldingAccess, PreparedUse, RegisteredUse, Registration},
    },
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

impl GeneralUses {
    pub(super) fn next_exception(&self) -> Result<Generation, Error> {
        if self.exception.state.is_some() {
            return Err(Error::Access);
        }
        self.exception.next_generation().ok_or(Error::Exhausted)
    }

    // The one exception is just beyond the fixed general slots. Its last
    // generation survives cancellation, completion and later rounds.
    pub(super) fn last_exception(&self, cell: CellId) -> UseId {
        let slot = Slot::new(self.capacity()).expect("prepaid exception position");
        let generation = self.exception.generation.expect("issued exception");
        UseId(Key::new(cell, slot, generation))
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct AccessSpec {
    pub round: CareId,
    pub control: HoldingIdentity,
    pub authority: HoldingAccess<CellPermit>,
    pub range: ByteRange,
}

/// The next exception in the uninterrupted joint Turn.
pub(in crate::basis) struct Plan<'held> {
    spec: AccessSpec,
    rights: Rights,
    receiver: ReceiverId,
    generation: Generation,
    _turn: TurnScope<'held>,
}

/// Only publication constructs this linear original. Its terms cannot be
/// replaced by a discovery snapshot. The Cell keeps the generation and
/// receiver, and retains the mapping until acceptance.
pub(in crate::basis) struct IssuedUse {
    spec: AccessSpec,
    rights: Rights,
    receiver: ReceiverId,
    key: Key<()>,
}

/// The original receiver now holds the actual mapping.
pub(in crate::basis) struct AdoptedUse {
    prepared: IssuedUse,
    storage: RetainedRange<'static>,
    registration: RegisteredUse,
}

impl IssuedUse {
    pub(in crate::basis) fn id(&self) -> UseId {
        self.spec.round.access(self.key)
    }

    pub(in crate::basis) fn spec(&self) -> AccessSpec {
        self.spec
    }

    /// The round supplies the Cell scope of this local exception key.
    pub(in crate::basis) fn history(&self) -> (CareId, Key<()>) {
        (self.spec.round, self.key)
    }
}

impl AdoptedUse {
    pub(in crate::basis) fn id(&self) -> UseId {
        self.prepared.id()
    }

    pub(in crate::basis) fn spec(&self) -> AccessSpec {
        self.prepared.spec()
    }

    pub(in crate::basis) fn history(&self) -> (CareId, Key<()>) {
        self.prepared.history()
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
    cell: CellLocator,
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

fn check_mode(state: &Maintained<'_>, rights: Rights) -> Result<(), Error> {
    if !matches!(rights, Rights::READ | Rights::WRITE)
        || (rights == Rights::WRITE && state.care.mode != CareMode::ReadWrite)
        || !matches!(state.material, GeneralMaterial::Retained(_))
    {
        return Err(Error::Access);
    }
    Ok(())
}

impl Maintained<'_> {
    // Discovery and settlement check the same physical owner. The byte
    // effect can already be complete while the receiver still has custody.
    fn check_exception(&self, id: UseId, receiver: ReceiverId) -> Result<UsePhase, Error> {
        if self.uses.exception.state != Some(receiver) || self.uses.last_exception(self.cell) != id
        {
            return Err(Error::Scope);
        }
        if !matches!(self.care.progress, RoundProgress::Quiescent { .. })
            || !self.uses.general_empty()
        {
            return Err(Error::Access);
        }
        match self.material {
            GeneralMaterial::Retained(_) => Ok(UsePhase::Issued),
            GeneralMaterial::WithCareReceiver => Ok(UsePhase::Adopted),
            GeneralMaterial::Unmapped => Err(Error::Access),
        }
    }
}

impl CellLocator {
    pub(in crate::basis) fn plan_access<'held>(
        self,
        held: &mut TurnAccess<'held>,
        spec: AccessSpec,
        after: Option<UseId>,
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
        // Publication consumes this boundary. Acceptance and settlement
        // identify the new exception by its own exact generation.
        if state.phase() != (CarePhase::Quiescent { after }) || !state.uses.is_empty() {
            return Err(Error::Access);
        }
        check_mode(&state, rights)?;
        Ok(Plan {
            spec,
            rights,
            receiver,
            generation: state.uses.next_exception()?,
            _turn: TurnScope::new(held),
        })
    }

    /// Publish a preflighted access in the same joint Turn as the receiver.
    pub(in crate::basis) fn publish_access<'held>(
        self,
        held: &mut TurnAccess<'held>,
        plan: Plan<'held>,
    ) -> IssuedUse {
        let state = self
            .maintained(held, plan.spec.round)
            .expect("preflighted round");
        let store = state.uses;
        assert_eq!(store.next_exception(), Ok(plan.generation));
        store
            .exception
            .advance(plan.generation, Some(plan.receiver));
        let slot = Slot::new(store.capacity()).expect("prepaid exception position");
        IssuedUse {
            spec: plan.spec,
            rights: plan.rights,
            receiver: plan.receiver,
            key: Key::new((), slot, plan.generation),
        }
    }

    fn check_acceptance(self, held: &mut TurnAccess<'_>, access: &IssuedUse) -> Result<(), Error> {
        let spec = access.spec;
        self.check_maintenance_control(held, spec.round, spec.control)?;
        check_authority(held, self, spec, access.rights, access.receiver)?;
        let state = self.maintained(held, spec.round)?;
        if state.check_exception(access.id(), access.receiver)? != UsePhase::Issued {
            return Err(Error::Access);
        }
        check_mode(&state, access.rights)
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
        let GeneralMaterial::Retained(storage) =
            mem::replace(state.material, GeneralMaterial::WithCareReceiver)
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
        access: &IssuedUse,
        expected: UsePhase,
    ) -> Result<(), Error> {
        let state = self.maintained(held, access.spec.round)?;
        if state.check_exception(access.id(), access.receiver)? != expected {
            return Err(Error::Access);
        }
        Ok(())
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
            *state.material = GeneralMaterial::Retained(storage);
        }
        assert_eq!(state.uses.last_exception(self.id()), access.id());
        assert_eq!(state.uses.exception.state.take(), Some(access.receiver));
        state.care.progress = RoundProgress::Synchronizing { after_access: true };
    }

    pub(in crate::basis) fn check_maintenance_receiver(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        access: UseId,
        receiver: ReceiverId,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        state.check_exception(access, receiver)?;
        Ok(())
    }
}

/// Every side owns a distinct physical instance. Reject aliasing before a
/// batch can consume the first preparation or return the first mapping.
pub(in crate::basis) fn check_distinct<const N: usize>(
    cells: &[CellLocator; N],
) -> Result<(), Error> {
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
    cells: [CellLocator; N],
    issued: [IssuedUse; N],
) -> Result<[AdoptedUse; N], (Error, [IssuedUse; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        let mut uses: [Option<PreparedUse>; N] = [const { None }; N];
        for (index, (cell, access)) in cells.into_iter().zip(&issued).enumerate() {
            cell.check_acceptance(held, access)?;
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
        Err(error) => return Err((error, issued)),
    };
    // Distinct Cell slots and nonoverlapping extents were checked above.
    // Each exact physical permit was then checked against its Cell; a branch
    // cannot authorize two Cells. Their pools can still coincide, which is
    // why aggregate supply was checked separately before publication.
    let mut issued = issued.into_iter();
    let mut uses = uses.into_iter();
    Ok(core::array::from_fn(|index| {
        let registration = uses
            .next()
            .expect("checked original use position")
            .expect("checked physical use")
            .publish(held);
        cells[index].accept_work(
            held,
            issued.next().expect("checked original side"),
            registration,
        )
    }))
}

/// Cancel all original preparations together. A rejected side leaves every
/// registration and physical mapping in its original owner.
pub(in crate::basis) fn cancel_all<const N: usize>(
    held: &mut TurnAccess<'_>,
    cells: [CellLocator; N],
    issued: [IssuedUse; N],
) -> Result<(), (Error, [IssuedUse; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        for (cell, access) in cells.into_iter().zip(&issued) {
            cell.check_settlement(held, access, UsePhase::Issued)?;
        }
        Ok(())
    })();
    if let Err(error) = checked {
        return Err((error, issued));
    }
    for (cell, access) in cells.into_iter().zip(issued) {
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
    cells: [CellLocator; N],
    adopted: [AdoptedUse; N],
) -> Result<(), (Error, [AdoptedUse; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        for (cell, access) in cells.into_iter().zip(&adopted) {
            cell.check_settlement(held, &access.prepared, UsePhase::Adopted)?;
            if !access.registration().registered(held)? {
                return Err(Error::Scope);
            }
        }
        Ok(())
    })();
    if let Err(error) = checked {
        return Err((error, adopted));
    }
    for (cell, access) in cells.into_iter().zip(adopted) {
        // Completion covers the entire batch, whose exact registrations were
        // checked above under this uninterrupted Turn.
        unsafe { cell.finish_access(held, access) };
    }
    Ok(())
}
