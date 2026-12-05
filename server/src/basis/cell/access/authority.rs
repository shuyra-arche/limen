//! Delegation and narrowing of a physical access ceiling.
use super::super::{
    AccessId, AccessPreparation, AccessRequest, Admission, Audience, ByteRange, CellId,
    CellOrigin, CellRef, Error, TurnAccess, TurnMode, TurnWorkspace,
};
use crate::basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess};

/// Physical byte access rights; the original issuer chooses the ceiling at Cell publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rights(u8);

impl Rights {
    pub const READ: Self = Self(1);
    pub const WRITE: Self = Self(2);
    pub const EXECUTE: Self = Self(4);
    pub const READ_WRITE: Self = Self(3);
    pub const READ_EXECUTE: Self = Self(5);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn covers(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// The ordinary physical access ceiling covers this exact instance and range.
#[derive(Clone, Copy)]
pub struct CellPermit {
    pub(in crate::basis::cell) cell: CellRef,
    pub(in crate::basis::cell) range: ByteRange,
    pub(in crate::basis::cell) rights: Rights,
    pub(in crate::basis::cell) audience: Option<super::super::Audience>,
}

impl CellPermit {
    pub(in crate::basis::cell) fn narrow(
        self,
        range: ByteRange,
        request: AccessRequest,
    ) -> Result<Self, Error> {
        if !self.range.covers(range) {
            return Err(Error::Scope);
        }
        let ceiling = AccessRequest {
            rights: self.rights,
            audience: self.audience,
        };
        let request = ceiling.narrow(request)?;
        Ok(Self {
            range,
            rights: request.rights,
            audience: request.audience,
            ..self
        })
    }
}

impl CellRef {
    /// Issuance never opens the physical gate. Maintenance-only audiences
    /// name the exact existing round and cannot become ordinary access.
    pub(in crate::basis::cell) fn check_issuance(
        self,
        held: &mut TurnAccess<'_>,
        request: AccessRequest,
    ) -> Result<(), Error> {
        match request.audience {
            Some(Audience::Maintenance { round, .. }) => {
                if !Rights::READ_WRITE.covers(request.rights) {
                    return Err(Error::Scope);
                }
                self.maintenance_phase(held, round)?;
                Ok(())
            }
            _ => self.check_open(held),
        }
    }
}

/// Derive from the actual installed physical holding, without obtaining the
/// original publication manager again. The exact Cell, all authorization
/// ancestors and the receiver join the final protected narrowing.
pub fn derive_access(
    source: HoldingAccess<CellPermit>,
    receiver: &'static DirectSlot<CellPermit>,
    range: ByteRange,
    request: AccessRequest,
    mode: TurnMode,
) -> Result<(HoldingAccess<CellPermit>, BranchRevoker), Error> {
    let mut discovery = TurnWorkspace::<HOLDING_TURNS>::new();
    let mut plan = discovery.plan();
    source.plan(&mut plan)?;
    let cell = plan.acquire(mode, |held| {
        source.resolve_distribution(held).map(|permit| permit.cell)
    })??;

    let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
    let mut plan = workspace.plan();
    source.plan(&mut plan)?;
    receiver.plan_publication(&mut plan);
    cell.slot().plan(&mut plan);
    plan.acquire(mode, |held| {
        let parent = source.resolve_distribution(held)?;
        if parent.cell.id() != cell.id() {
            return Err(Error::Scope);
        }
        let child = parent.narrow(range, request)?;
        cell.check_issuance(held, request)?;
        Ok(receiver.derive(held, source, child)?)
    })?
}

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
            if permit.cell.id() != id
                || !permit.range.covers(range)
                || !permit.rights.covers(request.rights)
            {
                return Err(Error::Scope);
            }
            if cell.state(&mut locked)?.ordinary()?.record()?.admission != Admission::Open {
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
