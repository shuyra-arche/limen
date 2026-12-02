//! Delegation and narrowing of a physical access ceiling.
use super::super::*;

/// A delegatable ceiling on one original ordinary Cell. A recipient can prepare
/// the exact selection or narrow it again. The original construction and Cell
/// still join every preparation and acceptance, including after a slot is reused.
#[derive(Clone, Copy)]
pub struct PhysicalGrant {
    source: &'static CellOrigin,
    cell: CellId,
    range: ByteRange,
    request: AccessRequest,
}

impl PhysicalGrant {
    pub fn narrow(self, range: ByteRange, request: AccessRequest) -> Result<Self, Error> {
        if !self.range.covers(range) {
            return Err(Error::Scope);
        }
        Ok(Self {
            range,
            request: self.request.narrow(request)?,
            ..self
        })
    }

    pub fn prepare(
        self,
        receiver: &'static AccessPreparation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        self.source
            .prepare(self.cell, self.range, self.request, receiver, mode)
    }
}

impl CellOrigin {
    pub fn grant(
        &'static self,
        id: CellId,
        range: ByteRange,
        request: AccessRequest,
        mode: TurnMode,
    ) -> Result<PhysicalGrant, Error> {
        let cell = self
            .0
            .acquire(|state| Ok::<_, Error>(Self::original(state, id)?.cell))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original Cell holding");
        cell.slot().plan(&mut plan);
        plan.acquire(mode, |held| {
            let (source, mut locked) = cell.slot().together(held, &self.0);
            let original = Self::original(source, id)?;
            let permit = original.holding.resolve()?;
            if permit.cell != id
                || permit.role != Role::Ordinary
                || !permit.range.covers(range)
                || !permit.rights.covers(request.rights)
            {
                return Err(Error::Scope);
            }
            if cell
                .state(&mut locked)?
                .cell
                .as_ref()
                .ok_or(Error::Scope)?
                .admission
                != Admission::Open
            {
                return Err(Error::Shut);
            }
            Ok(PhysicalGrant {
                source: self,
                cell: id,
                range,
                request,
            })
        })?
    }
}
