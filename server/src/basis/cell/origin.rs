//! Ordinary allocation disposition and its independently revocable physical grant.
use super::{
    AccessId, AccessPreparation, AccessRequest, Admission, AllocationId, ByteRange, Cell, CellId,
    CellPermit, CellRef, CellTurn, Error, LeafAuthorization, OrdinaryMaterial, Preparation,
    Retired, Role, TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace, pend,
};

pub(super) struct Construction {
    pub(super) cell: CellRef,
    pub(super) disposition: Option<Cell>,
    pub(super) holding: LeafAuthorization<CellPermit>,
}

/// Permanent receiving position for an ordinary RAM construction and its
/// first direct Pend holding. The disposition can leave for a real Flat
/// without moving or revoking that independent holding.
pub struct CellOrigin(pub(super) TurnLock<Option<Construction>>);

impl CellOrigin {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    /// Recover the original publication by its exact Allocation identity.
    pub fn locate(&self, allocation: AllocationId) -> Result<Option<CellId>, Error> {
        Ok(self.0.acquire(|state| {
            state.as_ref().and_then(|record| {
                (record.cell.allocation() == allocation).then_some(record.cell.id())
            })
        })?)
    }

    pub(super) fn original(
        state: &mut Option<Construction>,
        id: CellId,
    ) -> Result<&mut Construction, Error> {
        state
            .as_mut()
            .filter(|record| record.cell.id() == id)
            .ok_or(Error::Scope)
    }

    /// Observe the direct holding's current ceiling, not access authority
    /// that can be reused after dropping this protection.
    pub fn initial_range(&self, id: CellId) -> Result<ByteRange, Error> {
        self.0.acquire(|state| {
            let record = Self::original(state, id)?;
            let permit = record.holding.resolve()?;
            Ok(permit.range)
        })?
    }

    /// The trusted construction receiver closes its own first branch,
    /// independently of the original Allocation spending branch.
    pub fn revoke(&self, id: CellId) -> Result<(), Error> {
        self.0.acquire(|state| {
            Self::original(state, id)?.holding.shut();
            Ok(())
        })?
    }

    /// Settle the direct operation holding without releasing disposition.
    pub fn release_grant(&self, id: CellId) -> Result<(), Error> {
        self.0.acquire(|state| {
            Self::original(state, id)?.holding.consume()?;
            Ok(())
        })?
    }

    /// Register one physical byte access in the original supplied receiver.
    /// No hardware or ordinary byte access is authorized by preparation.
    pub fn prepare(
        &'static self,
        id: CellId,
        range: ByteRange,
        request: impl Into<AccessRequest>,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let request = request.into();
        let expected = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell))??;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        self.plan_access_preparation(&mut plan, expected, receiver);
        plan.acquire(mode, |held| {
            self.prepare_locked(held, expected, range, request, receiver)
        })?
    }

    pub(in crate::basis) fn plan_access_preparation<'a>(
        &'a self,
        plan: &mut TurnPlan<'a, '_>,
        expected: CellRef,
        receiver: &'static AccessPreparation,
    ) {
        plan.insert(&self.0).expect("original construction");
        expected.slot().plan(plan);
        plan.insert(&receiver.0).expect("original access receiver");
    }

    /// Prepare access to the already selected Cell in the same Turn as its
    /// caller's checks, using only the original live physical authorization.
    pub(in crate::basis) fn prepare_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        expected: CellRef,
        range: ByteRange,
        request: AccessRequest,
        receiver: &'static AccessPreparation,
    ) -> Result<AccessId, Error> {
        let rights = request.rights;
        if held.access(&receiver.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let slot = expected.slot();
        let id = expected.id();
        let (construction, state) = held.access_pair(&self.0, &slot.0).ok_or(Error::Scope)?;
        let original = Self::original(construction, id)?;
        let permit = original.holding.resolve()?;
        if permit.cell != id
            || permit.role != Role::Ordinary
            || !permit.range.covers(range)
            || !permit.rights.covers(rights)
        {
            return Err(Error::Scope);
        }
        let mut locked = CellTurn { slot, state };
        let state = expected.state(&mut locked)?;
        let slot_body = state.ordinary_mut().map_err(|_| Error::Access)?;
        let record = slot_body.record()?;
        if record.admission != Admission::Open {
            return Err(Error::Shut);
        }
        if !matches!(record.storage, OrdinaryMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let access = slot_body
            .accesses
            .prepare(id, range, rights, receiver, self)?;
        let id = access.id;
        *held.access(&receiver.0).expect("original access receiver") = Some(Preparation {
            slot,
            #[cfg(limen_target)]
            source: self,
            #[cfg(limen_target)]
            audience: request.audience,
            access,
        });
        Ok(id)
    }

    /// Permanently close physical admission independently of the first
    /// authorization branch. Existing preparations and accepted uses retain
    /// their original settlement paths.
    pub fn shut(&self, id: CellId, mode: TurnMode) -> Result<(), Error> {
        let slot = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell.slot()))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original construction");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (construction, mut locked) = slot.together(held, &self.0);
            let original = Self::original(construction, id)?;
            if original.disposition.is_none() {
                return Err(Error::Access);
            }
            let record = original
                .cell
                .state(&mut locked)?
                .ordinary_mut()?
                .record_mut()?;
            record.admission = Admission::Shut;
            Ok(())
        })?
    }

    /// Return the original Cell only after all access registrations settle.
    /// The real receiver takes the exact original Allocation retirement;
    /// refund remains an independent Allocator operation.
    ///
    /// # Safety
    /// The receiver belongs to the actual durable return owner. Preserve
    /// the backing storage and original mapping until this transfer.
    pub unsafe fn retire(
        &self,
        id: CellId,
        receiver: &mut Option<Retired>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if receiver.is_some() {
            return Err(Error::Occupied);
        }
        let slot = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell.slot()))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original construction");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (construction, mut cell_locked) = slot.together(held, &self.0);
            let original = Self::original(construction, id)?;
            let cell = original.disposition.as_ref().ok_or(Error::Access)?;
            let retired = unsafe { cell.retire_ordinary(&mut cell_locked) }?;
            // Every admitted preparation must be settled before transferring
            // the original disposition to the return owner.
            original.holding.shut();
            match original.holding.consume() {
                Ok(_) | Err(pend::Error::Exhausted) => {}
                Err(_) => unreachable!("direct holding consumption"),
            }
            *receiver = Some(retired);
            *construction = None;
            Ok(())
        })?
    }
}

impl Default for CellOrigin {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(limen_target)]
impl super::CellPermit {
    pub(in crate::basis) fn snapshot_window(mut self, range: ByteRange) -> Result<Self, Error> {
        if self.role != Role::Ordinary
            || self.rights != super::Rights::READ
            || !self.range.covers(range)
        {
            return Err(Error::Scope);
        }
        self.range = range;
        Ok(self)
    }

    pub(in crate::basis) fn check_snapshot(
        self,
        id: CellId,
        range: ByteRange,
    ) -> Result<(), Error> {
        if self.cell != id {
            return Err(Error::Scope);
        }
        self.snapshot_window(range).map(|_| ())
    }
}

#[cfg(limen_target)]
impl CellOrigin {
    pub(in crate::basis) fn read_snapshot(
        &'static self,
        held: &mut TurnAccess<'_>,
        expected: CellRef,
        permit: CellPermit,
        range: ByteRange,
        output: &mut [u8],
    ) -> Result<(), Error> {
        let id = expected.id();
        permit.check_snapshot(id, range)?;
        if range.length().as_usize() != Some(output.len()) {
            return Err(Error::Scope);
        }
        let (source, mut cell) = expected.slot().together(held, &self.0);
        let original = Self::original(source, id)?;
        original.holding.resolve()?.check_snapshot(id, range)?;
        let record = expected.state(&mut cell)?.ordinary()?.record()?;
        if record.admission != Admission::Open {
            return Err(Error::Shut);
        }
        let OrdinaryMaterial::Retained(storage) = &record.storage else {
            return Err(Error::Access);
        };
        // Snapshot construction publishes only read rights. Both the first
        // holding and the physical Cell remain protected through this read.
        unsafe {
            storage
                .bytes_in(range)
                .ok_or(Error::Scope)?
                .read_into(output)
        };
        Ok(())
    }
}
