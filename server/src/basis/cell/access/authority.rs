//! Delegation and narrowing of a physical access ceiling.
use super::super::{
    AccessRequest, Audience, ByteRange, CellId, CellRef, CellSlot, Error, TurnAccess, TurnMode,
    TurnWorkspace,
};
use crate::basis::pend::{
    BranchRevoker, DerivationSupply, DirectSlot, HOLDING_PINS, HOLDING_TURNS, HoldingAccess,
    HoldingSlot, PendPool,
};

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

impl HoldingAccess<CellPermit> {
    /// Check the actual physical holding for this exact original Cell.
    /// The caller protects the Cell and complete holding path in one Turn.
    pub(in crate::basis::cell) fn check_access(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellId,
        slot: &'static CellSlot,
        range: ByteRange,
        request: AccessRequest,
    ) -> Result<(), Error> {
        let permit = self.resolve(held)?.narrow(range, request)?;
        if permit.cell.id() != cell || !core::ptr::eq(permit.cell.slot(), slot) {
            return Err(Error::Scope);
        }
        Ok(())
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
    let cell = distributing_cell(source, mode)?;

    let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    source.plan(&mut plan)?;
    receiver.plan_publication(&mut plan);
    cell.slot().plan(&mut plan);
    plan.acquire(mode, |held| {
        let child = narrow_access(held, source, cell, range, request)?;
        Ok(receiver.derive(held, source, child)?)
    })?
}

/// Derive an independently stored child into its exact receive position.
pub fn derive_pooled_access(
    source: HoldingAccess<CellPermit>,
    pool: &'static PendPool<CellPermit>,
    receiver: &'static HoldingSlot<CellPermit>,
    range: ByteRange,
    request: AccessRequest,
    mode: TurnMode,
) -> Result<(HoldingAccess<CellPermit>, BranchRevoker), Error> {
    let cell = distributing_cell(source, mode)?;
    let supply = DerivationSupply::Pool(pool);
    let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    source.plan(&mut plan)?;
    supply.plan(&mut plan);
    receiver.plan(&mut plan);
    cell.slot().plan(&mut plan);
    plan.acquire(mode, |held| {
        let child = narrow_access(held, source, cell, range, request)?;
        let receiver = receiver.prepare(held)?;
        Ok(supply.derive(source, held, receiver, child)?)
    })?
}

fn distributing_cell(source: HoldingAccess<CellPermit>, mode: TurnMode) -> Result<CellRef, Error> {
    let mut discovery = TurnWorkspace::<HOLDING_TURNS>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = discovery.plan_with_pins(&mut pins);
    source.plan(&mut plan)?;
    Ok(plan.acquire(mode, |held| {
        source.resolve_distribution(held).map(|permit| permit.cell)
    })??)
}

fn narrow_access(
    held: &mut TurnAccess<'_>,
    source: HoldingAccess<CellPermit>,
    cell: CellRef,
    range: ByteRange,
    request: AccessRequest,
) -> Result<CellPermit, Error> {
    let parent = source.resolve_distribution(held)?;
    if parent.cell.id() != cell.id() {
        return Err(Error::Scope);
    }
    let child = parent.narrow(range, request)?;
    cell.check_issuance(held, request)?;
    Ok(child)
}
