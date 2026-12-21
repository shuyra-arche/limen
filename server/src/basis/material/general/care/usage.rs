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

/// Valid only in the Turn which checked this exact round and exception.
pub(in crate::basis) struct Plan<'held> {
    spec: AccessSpec,
    generation: Generation,
    receiver: ReceiverId,
    _turn: TurnScope<'held>,
}

struct Request {
    spec: AccessSpec,
    position: Key<()>,
}

impl Request {
    fn id(&self) -> grip::Id {
        self.spec.round.access(self.position)
    }
}

/// The original mapping and the edge that keeps its physical grant alive
/// always move together. Only this owner can construct or return them.
struct Material {
    mapping: RetainedRange<'static>,
    usage: RegisteredUse,
}

/// The same ordered requests survive admission. All mappings change hands
/// together, including when the two grants draw on a single edge pool.
pub(in crate::basis) struct Access<const N: usize> {
    requests: [Request; N],
    materials: Option<[Material; N]>,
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
            generation: state.exception.next_exception()?,
            receiver,
            _turn: TurnScope::new(held),
        })
    }

    fn publish_access<'held>(self, held: &mut TurnAccess<'held>, plan: Plan<'held>) -> Request {
        let state = self
            .maintained(held, plan.spec.round)
            .expect("preflighted round");
        let store = state.exception;
        assert_eq!(store.next_exception(), Ok(plan.generation));
        store.advance(plan.generation, Some(plan.receiver));
        let slot = Slot::new(state.grips.capacity()).expect("prepaid exception position");
        Request {
            spec: plan.spec,
            position: Key::new((), slot, plan.generation),
        }
    }

    fn check_acceptance(
        self,
        held: &mut TurnAccess<'_>,
        rights: Rights,
        receiver: ReceiverId,
        access: &Request,
    ) -> Result<(), Error> {
        let spec = access.spec;
        self.check_maintenance_control(held, spec.round, spec.control)?;
        check_authority(held, self, spec, rights, receiver)?;
        let state = self.maintained(held, spec.round)?;
        state.check_exception(access.id(), receiver)?;
        check_mode(&state, rights)
    }

    fn take_mapping(self, held: &mut TurnAccess<'_>, round: CareId) -> RetainedRange<'static> {
        let state = self.maintained(held, round).expect("preflighted round");
        let GeneralMaterial::Retained(mapping) =
            mem::replace(state.material, GeneralMaterial::WithCareReceiver)
        else {
            unreachable!("preflighted retained mapping");
        };
        mapping
    }

    // Both exits consume the original stable boundary, even on cancellation.
    fn settle(
        self,
        held: &mut TurnAccess<'_>,
        receiver: ReceiverId,
        request: &Request,
        mapping: Option<RetainedRange<'static>>,
    ) {
        let id = request.id();
        let state = self
            .maintained(held, request.spec.round)
            .expect("preflighted round");
        if let Some(mapping) = mapping {
            *state.material = GeneralMaterial::Retained(mapping);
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

impl<const N: usize> Access<N> {
    pub(in crate::basis) fn publish<'held>(
        held: &mut TurnAccess<'held>,
        cells: [CellLocator; N],
        plans: [Plan<'held>; N],
    ) -> Self {
        let mut cells = cells.into_iter();
        let requests = plans.map(|plan| {
            cells
                .next()
                .expect("one Cell per plan")
                .publish_access(held, plan)
        });
        Self {
            requests,
            materials: None,
        }
    }

    pub(in crate::basis) fn ids(&self) -> [grip::Id; N] {
        self.requests.each_ref().map(Request::id)
    }

    pub(in crate::basis) fn spec(&self, index: usize) -> AccessSpec {
        self.requests[index].spec
    }

    pub(in crate::basis) fn history(&self, index: usize) -> (CareId, Key<()>) {
        let request = &self.requests[index];
        (request.spec.round, request.position)
    }

    pub(in crate::basis) fn has_material(&self) -> bool {
        self.materials.is_some()
    }

    pub(in crate::basis) fn registrations(&self) -> Option<[Registration; N]> {
        self.materials
            .as_ref()
            .map(|materials| materials.each_ref().map(|m| m.usage.locator()))
    }

    /// The caller must claim exclusive execution before using these spans.
    pub(in crate::basis) fn bytes(&self) -> Result<Option<[RetainedBytes; N]>, Error> {
        let Some(materials) = &self.materials else {
            return Ok(None);
        };
        let mut spans = [const { None }; N];
        for ((span, request), material) in spans.iter_mut().zip(&self.requests).zip(materials) {
            *span = Some(
                material
                    .mapping
                    .bytes_in(request.spec.range)
                    .ok_or(Error::Scope)?,
            );
        }
        Ok(Some(spans.map(|span| span.expect("checked retained span"))))
    }

    /// No Cell gives up its mapping until every grant and the combined
    /// demand on each shared pool have passed under the same protection.
    pub(in crate::basis) fn accept_all(
        &mut self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        receiver: ReceiverId,
        rights: [Rights; N],
    ) -> Result<(), Error> {
        if self.materials.is_some() {
            return Err(Error::Access);
        }
        check_distinct(&cells)?;
        let mut uses = [const { None }; N];
        for (index, (cell, request)) in cells.into_iter().zip(&self.requests).enumerate() {
            cell.check_acceptance(held, rights[index], receiver, request)?;
            uses[index] = Some(
                request
                    .spec
                    .authority
                    .prepare_use(held, request.id().consumer::<Material>())?,
            );
        }
        PreparedUse::check_group(held, uses.iter().flatten())?;

        let mut uses = uses.into_iter();
        self.materials = Some(core::array::from_fn(|index| {
            let usage = uses
                .next()
                .flatten()
                .expect("checked physical use")
                .publish(held);
            let mapping = cells[index].take_mapping(held, self.requests[index].spec.round);
            Material { mapping, usage }
        }));
        Ok(())
    }

    // Separate the two exit frames to bound the AArch64 Debug dispatcher stack.
    #[inline(never)]
    pub(in crate::basis) fn cancel_all(
        &self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        receiver: ReceiverId,
    ) -> Result<(), Error> {
        if self.materials.is_some() {
            return Err(Error::Access);
        }
        check_distinct(&cells)?;
        for (cell, request) in cells.into_iter().zip(&self.requests) {
            let state = cell.maintained(held, request.spec.round)?;
            if !matches!(
                state.check_exception(request.id(), receiver)?,
                GeneralMaterial::Retained(_)
            ) {
                return Err(Error::Access);
            }
        }
        for (cell, request) in cells.into_iter().zip(&self.requests) {
            cell.settle(held, receiver, request, None);
        }
        Ok(())
    }

    /// # Safety
    /// The receiver observed completion of this exact operation. All byte
    /// accesses ended before the executor published completion.
    #[inline(never)]
    pub(in crate::basis) unsafe fn finish_all(
        &mut self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        receiver: ReceiverId,
    ) -> Result<(), Error> {
        let materials = self.materials.as_ref().ok_or(Error::Access)?;
        check_distinct(&cells)?;
        for ((cell, request), material) in cells.into_iter().zip(&self.requests).zip(materials) {
            let state = cell.maintained(held, request.spec.round)?;
            if !matches!(
                state.check_exception(request.id(), receiver)?,
                GeneralMaterial::WithCareReceiver
            ) {
                return Err(Error::Access);
            }
            if material.usage.locator().retirement_target(held)?
                != Some(request.id().consumer::<Material>())
            {
                return Err(Error::Scope);
            }
        }

        self.return_all(held, cells, receiver);
        Ok(())
    }

    // Only finish_all can reach this commit, under the same joint Turn.
    fn return_all(
        &mut self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        receiver: ReceiverId,
    ) {
        let materials = self.materials.take().expect("checked original mappings");
        for ((cell, request), material) in cells.into_iter().zip(&self.requests).zip(materials) {
            cell.settle(held, receiver, request, Some(material.mapping));
            material.usage.release(held);
        }
    }
}
