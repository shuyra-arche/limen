//! Linear byte access to maintained Cells, transferred as a checked batch.

use crate::basis::pend::HoldingIdentity;
use crate::utils::sync::treaty::TurnScope;
use core::{mem, ptr};

use metal::model::ByteRange;

use super::{CareId, CareMode, CarePhase, Maintained, RoundProgress};
use {
    crate::basis::{
        cell::CellId,
        material::{
            CellLocator, CellPermit, Error, GeneralMaterial, Generation, Key, Rights, Slot,
            TurnAccess, full_range, grip,
        },
        pend::{HoldingAccess, PreparedUse, RegisteredUse, Registration},
    },
    metal::memory::access::treaty::ram::{RetainedBytes, RetainedRange},
};

const MAX_BYTES: u64 = 4096;

/// Identity of the actual resident destination. The original Cell, round
/// and access generation distinguish different uses of the same position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ReceiverId(core::num::NonZeroUsize);

impl ReceiverId {
    pub(in crate::basis) fn of<T>(receiver: &'static T) -> Self {
        assert_ne!(core::mem::size_of::<T>(), 0);
        Self(ptr::NonNull::from_ref(receiver).addr())
    }
}

pub(in crate::basis::material::general) type Exception =
    crate::utils::identity::treaty::LocalPosition<Option<ReceiverId>>;

impl Exception {
    pub(super) fn next_exception(&self) -> Result<Generation, Error> {
        if self.state.is_some() {
            return Err(Error::Access);
        }
        self.next_generation().ok_or(Error::Exhausted)
    }

    // The one exception is just beyond the fixed general slots. Its last
    // generation survives cancellation, completion and later rounds.
    pub(super) fn last_exception(&self, cell: CellId, capacity: usize) -> grip::Id {
        let slot = Slot::new(capacity).expect("prepaid exception position");
        let generation = self.generation.expect("issued exception");
        grip::Id(Key::new(cell, slot, generation))
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct AccessSpec {
    pub round: CareId,
    pub control: HoldingIdentity,
    pub authority: HoldingAccess<CellPermit>,
    pub range: ByteRange,
}

/// Only publication can exchange a preflight for a local access key.
/// The receiver is already registered at the original Cell. Acceptance
/// exchanges the admitted right for the actual mapping and registration.
pub(in crate::basis) struct Access<P, M> {
    spec: AccessSpec,
    position: P,
    material: M,
}

pub(in crate::basis) type Plan<'held> = Access<(Generation, ReceiverId, TurnScope<'held>), Rights>;
/// A prepaid position and the requested rights. No bytes have moved yet.
pub(in crate::basis) type Ticket = Access<Key<()>, Rights>;
/// The original retained mapping and its physical registration travel together.
pub(in crate::basis) type Work = Access<Key<()>, (RetainedRange<'static>, RegisteredUse)>;

impl<M> Access<Key<()>, M> {
    pub(in crate::basis) fn id(&self) -> grip::Id {
        self.spec.round.access(self.position)
    }

    pub(in crate::basis) fn spec(&self) -> AccessSpec {
        self.spec
    }

    /// The round supplies the Cell scope of this local exception key.
    pub(in crate::basis) fn history(&self) -> (CareId, Key<()>) {
        (self.spec.round, self.position)
    }
}

impl Work {
    pub(in crate::basis) fn registration(&self) -> Registration {
        self.material.1.locator()
    }

    /// A temporary checked byte span. The caller must establish exclusive
    /// execution of the actual effect and retain this accepted access until
    /// it has published completion.
    pub(in crate::basis) fn bytes(&self) -> Option<RetainedBytes> {
        self.material.0.bytes_in(self.spec.range)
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
        grip::Spec::for_maintenance(spec.round, receiver, rights),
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
    fn check_exception(
        &self,
        id: grip::Id,
        receiver: ReceiverId,
    ) -> Result<&GeneralMaterial, Error> {
        if self.exception.state != Some(receiver)
            || self
                .exception
                .last_exception(self.cell, self.grips.capacity())
                != id
        {
            return Err(Error::Scope);
        }
        if !matches!(self.care.progress, RoundProgress::Quiescent { .. }) || !self.grips.is_empty()
        {
            return Err(Error::Access);
        }
        match self.material {
            GeneralMaterial::Retained(_) | GeneralMaterial::WithCareReceiver => Ok(self.material),
            GeneralMaterial::Unmapped => Err(Error::Access),
        }
    }
}

impl CellLocator {
    pub(in crate::basis) fn plan_access<'held>(
        self,
        held: &mut TurnAccess<'held>,
        spec: AccessSpec,
        after: Option<grip::Id>,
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
        if state.phase() != (CarePhase::Quiescent { after }) || !state.drained() {
            return Err(Error::Access);
        }
        check_mode(&state, rights)?;
        Ok(Plan {
            spec,
            position: (
                state.exception.next_exception()?,
                receiver,
                TurnScope::new(held),
            ),
            material: rights,
        })
    }

    /// Publish a preflighted access in the same joint Turn as the receiver.
    pub(in crate::basis) fn publish_access<'held>(
        self,
        held: &mut TurnAccess<'held>,
        plan: Plan<'held>,
    ) -> Ticket {
        let state = self
            .maintained(held, plan.spec.round)
            .expect("preflighted round");
        let store = state.exception;
        let (generation, receiver, _) = plan.position;
        assert_eq!(store.next_exception(), Ok(generation));
        store.advance(generation, Some(receiver));
        let slot = Slot::new(state.grips.capacity()).expect("prepaid exception position");
        Ticket {
            spec: plan.spec,
            position: Key::new((), slot, generation),
            material: plan.material,
        }
    }

    fn check_acceptance(
        self,
        held: &mut TurnAccess<'_>,
        receiver: ReceiverId,
        access: &Ticket,
    ) -> Result<(), Error> {
        let spec = access.spec;
        self.check_maintenance_control(held, spec.round, spec.control)?;
        check_authority(held, self, spec, access.material, receiver)?;
        let state = self.maintained(held, spec.round)?;
        state.check_exception(access.id(), receiver)?;
        check_mode(&state, access.material)
    }

    /// Move the original material after all sides are checked in this Turn.
    fn accept_work(
        self,
        held: &mut TurnAccess<'_>,
        prepared: Ticket,
        registration: RegisteredUse,
    ) -> Work {
        let state = self
            .maintained(held, prepared.spec().round)
            .expect("preflighted round");
        let GeneralMaterial::Retained(storage) =
            mem::replace(state.material, GeneralMaterial::WithCareReceiver)
        else {
            unreachable!("preflighted retained mapping");
        };
        Work {
            spec: prepared.spec,
            position: prepared.position,
            material: (storage, registration),
        }
    }

    /// The original receiver and every side were checked in this Turn.
    /// For an adopted access the caller also observed actual completion.
    fn settle<M>(
        self,
        held: &mut TurnAccess<'_>,
        receiver: ReceiverId,
        access: Access<Key<()>, M>,
        recover: impl FnOnce(M) -> Option<RetainedRange<'static>>,
    ) {
        let id = access.id();
        let state = self
            .maintained(held, access.spec().round)
            .expect("preflighted round");
        if let Some(storage) = recover(access.material) {
            *state.material = GeneralMaterial::Retained(storage);
        }
        assert_eq!(
            state
                .exception
                .last_exception(self.id(), state.grips.capacity()),
            id
        );
        assert_eq!(state.exception.state.take(), Some(receiver));
        state.care.progress = RoundProgress::Synchronizing { after_access: true };
    }

    pub(in crate::basis) fn check_maintenance_receiver(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        access: grip::Id,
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
    receiver: ReceiverId,
    issued: [Ticket; N],
) -> Result<[Work; N], (Error, [Ticket; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        let mut uses: [Option<PreparedUse>; N] = [const { None }; N];
        for (index, (cell, access)) in cells.into_iter().zip(&issued).enumerate() {
            cell.check_acceptance(held, receiver, access)?;
            uses[index] = Some(
                access
                    .spec
                    .authority
                    .prepare_use(held, access.id().consumer::<Work>())?,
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
    receiver: ReceiverId,
    issued: [Ticket; N],
) -> Result<(), (Error, [Ticket; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        for (cell, access) in cells.into_iter().zip(&issued) {
            let state = cell.maintained(held, access.spec.round)?;
            if !matches!(
                state.check_exception(access.id(), receiver)?,
                GeneralMaterial::Retained(_)
            ) {
                return Err(Error::Access);
            }
        }
        Ok(())
    })();
    if let Err(error) = checked {
        return Err((error, issued));
    }
    for (cell, access) in cells.into_iter().zip(issued) {
        cell.settle(held, receiver, access, |_| None);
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
    receiver: ReceiverId,
    adopted: [Work; N],
) -> Result<(), (Error, [Work; N])> {
    let checked = (|| {
        check_distinct(&cells)?;
        for (cell, access) in cells.into_iter().zip(&adopted) {
            let state = cell.maintained(held, access.spec.round)?;
            if !matches!(
                state.check_exception(access.id(), receiver)?,
                GeneralMaterial::WithCareReceiver
            ) {
                return Err(Error::Access);
            }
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
        let registration = access.registration();
        cell.settle(held, receiver, access, |(storage, _)| Some(storage));
        registration
            .unregister(held)
            .expect("original maintenance physical registration");
    }
    Ok(())
}
