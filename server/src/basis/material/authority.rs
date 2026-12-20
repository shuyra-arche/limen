//! Delegation and narrowing of a physical access ceiling.
use crate::basis::pend::Derivation;
use crate::basis::pend::{
    BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, HoldingSlot, PendPool,
};
use crate::basis::{
    cell::CellId,
    material::{
        Audience, ByteRange, CellLocator, CellStorage, Error, TurnAccess, TurnMode, TurnWorkspace,
        grip,
    },
};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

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

/// The general physical access ceiling covers this exact instance and range.
#[derive(Clone, Copy)]
pub struct CellPermit {
    pub(in crate::basis::material) cell: CellLocator,
    pub(in crate::basis::material) range: ByteRange,
    pub(in crate::basis::material) rights: Rights,
    pub(in crate::basis::material) audience: Option<crate::basis::material::Audience>,
}

impl CellPermit {
    pub(in crate::basis::material) fn narrow(
        self,
        range: ByteRange,
        request: grip::Spec,
    ) -> Result<Self, Error> {
        if !self.range.covers(range) {
            return Err(Error::Scope);
        }
        let ceiling = grip::Spec {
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
    pub(in crate::basis::material) fn check_access(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellId,
        slot: &'static CellStorage,
        range: ByteRange,
        request: grip::Spec,
    ) -> Result<(), Error> {
        let permit = self.resolve(held)?.narrow(range, request)?;
        if permit.cell.id() != cell || !core::ptr::eq(permit.cell.slot(), slot) {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl CellLocator {
    /// Issuance never opens the physical gate. Care-only audiences
    /// name the exact existing round and cannot become general access.
    pub(in crate::basis::material) fn check_issuance(
        self,
        held: &mut TurnAccess<'_>,
        request: grip::Spec,
    ) -> Result<(), Error> {
        match request.audience {
            Some(Audience::Care { round, .. }) => {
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

/// Derive an independently stored child into its exact receive position.
pub fn derive_access(
    source: HoldingAccess<CellPermit>,
    pool: &'static PendPool<CellPermit>,
    receiver: &'static HoldingSlot<CellPermit>,
    range: ByteRange,
    request: grip::Spec,
    mode: TurnMode,
) -> Result<(HoldingAccess<CellPermit>, BranchRevoker), Error> {
    let cell = distributing_cell(source, mode)?;
    let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    source.plan(&mut plan)?;
    pool.plan_publication(&mut plan);
    receiver.plan(&mut plan);
    cell.slot().plan(&mut plan);
    plan.acquire(mode, |held| {
        let child = narrow_access(held, source, cell, range, request)?;
        let proof = Derivation::new(held, source, child, DeriveSeal(()), |_, _| {});
        Ok(proof.commit(pool, receiver)?)
    })?
}

fn distributing_cell(
    source: HoldingAccess<CellPermit>,
    mode: TurnMode,
) -> Result<CellLocator, Error> {
    let mut discovery = TurnWorkspace::<{ HOLDING_TURNS - 1 }>::new();
    let mut pins = [const { None }; HOLDING_PINS];
    let mut plan = discovery.plan_with_pins(&mut pins);
    source.plan_authority(&mut plan)?;
    Ok(plan.acquire(mode, |held| {
        source.resolve_distribution(held).map(|permit| permit.cell)
    })??)
}

fn narrow_access(
    held: &mut TurnAccess<'_>,
    source: HoldingAccess<CellPermit>,
    cell: CellLocator,
    range: ByteRange,
    request: grip::Spec,
) -> Result<CellPermit, Error> {
    let parent = source.resolve_distribution(held)?;
    if parent.cell.id() != cell.id() {
        return Err(Error::Scope);
    }
    let child = parent.narrow(range, request)?;
    cell.check_issuance(held, request)?;
    Ok(child)
}
