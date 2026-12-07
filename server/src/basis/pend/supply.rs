//! Shared record supply and bounded recovery of actual pooled branches.

use crate::basis::qualification::{Issue, Private, Receive};
use crate::metal::{
    memory::allocator::treaty::pool::{ManagedCursor, ManagedDiscovery, StableKey, StablePhase},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    BranchRevoker, Error, HoldingAccess, HoldingSlot, PendId, PendLocator, PendPool,
    PreparedPosition, RootRef, Sweep,
    branch::Ancestry,
    holding::{HeldPend, RootReceipt},
    location::lookup_error,
    record::Pend,
    reference::PendRef,
};

/// Independent supply and receive appointments for a root grant.
/// Only the original domain issuer may publish through this appointment.
pub struct RootSupply<Permit: 'static> {
    records: &'static PendPool<Permit>,
    receiver: &'static HoldingSlot<Permit>,
}

impl<Permit: Copy + Send + Sync> RootSupply<Permit> {
    pub const fn new(
        records: &'static PendPool<Permit>,
        receiver: &'static HoldingSlot<Permit>,
    ) -> Self {
        Self { records, receiver }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.records.plan_publication(plan);
        self.receiver.plan(plan);
    }

    pub(in crate::basis) fn issue(
        self,
        held: &mut TurnAccess<'_>,
        origin: RootRef,
        permit: Permit,
        _seal: impl Issue<Permit>,
        finish: impl FnOnce(&mut TurnAccess<'_>, HoldingAccess<Permit>),
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let result = origin.issue_with(held, |held| {
            let (holding, revoker) = self.install(held, origin, permit)?;
            Ok::<_, Error>((holding, (holding, revoker)))
        })?;
        finish(held, result.0);
        Ok(result)
    }

    /// Check the exact typed receiver and record supply without publishing.
    pub(in crate::basis) fn preflight(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.receiver.prepare(held)?.check::<Permit>(held)?;
        self.records.check_publications(held, 1)
    }

    /// Raw installation is only available inside Pend, where the Origin index
    /// is updated as part of the same publication.
    pub(super) fn install(
        self,
        held: &mut TurnAccess<'_>,
        origin: RootRef,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receiver = self.receiver.prepare(held)?;
        self.records.issue_root(held, receiver, permit, origin)
    }
}

/// A bounded pass through one actual shared supply and selection.
/// Restart with a fresh cursor when changing the supply or Origin.
/// It retains no object or retirement obligation.
#[derive(Default)]
pub struct RecordCursor(ManagedCursor);

pub enum RecordDiscovery<Permit: 'static> {
    Found(PooledRecord<Permit>),
    More,
    End,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetirementProgress {
    Reclaimed(PendId),
    More,
    End,
}

/// An exact weak recovery observation, not a new base owner or held grant.
pub struct PooledRecord<Permit: 'static> {
    supply: &'static PendPool<Permit>,
    key: StableKey<'static>,
}

impl<Permit: Copy + Send + Sync> PooledRecord<Permit> {
    fn locator(&self) -> PendLocator {
        PendLocator::pooled(&self.supply.scope, self.key)
    }

    pub fn pend_id(&self) -> PendId {
        self.locator().id()
    }

    pub fn resume_revocation(&self) -> Result<Option<Sweep>, Error> {
        let phase = self
            .supply
            .records
            .inspect_managed(self.key, |_, phase| phase)
            .map_err(lookup_error)?;
        let original = self.locator();
        if phase == StablePhase::Published && original.is_shut()? {
            Ok(Some(Sweep(original)))
        } else {
            Ok(None)
        }
    }

    pub fn reclaim(&self, mode: TurnMode) -> Result<(), Error> {
        self.supply.reclaim_key(self.key, mode)
    }
}

impl<Permit: Copy + Send + Sync> PendPool<Permit> {
    pub(crate) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = self.records.plan(plan);
    }

    /// Check all slots and publication numbers used by a single joint issue.
    /// Callers retain the actual pool Turn until the whole group is installed.
    pub(in crate::basis) fn check_publications(
        &self,
        held: &mut TurnAccess<'_>,
        count: usize,
    ) -> Result<(), Error> {
        self.records
            .check_publications_held(held, count)
            .map_err(Error::Pool)
    }

    /// Install one root of a domain's already preflighted founding group.
    /// The original publisher attaches the resulting root in this Turn.
    pub(super) fn issue_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
        origin: RootRef,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let receipt = self.issue_root_receipt(held, receiver, permit, origin)?;
        Ok((receipt.holding(), receipt.revoker()))
    }

    /// The exact founding receipt is a projection of the installed holding,
    /// not a second record or an independently constructible revoker.
    pub(super) fn issue_root_receipt(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
        origin: RootRef,
    ) -> Result<RootReceipt<Permit>, Error> {
        receiver.check::<Permit>(held)?;
        let (_, reference) = self.publish_record(held, &permit, Ancestry::Origin(origin))?;
        Ok(RootReceipt::published(
            receiver.install(held, HeldPend(reference)),
        ))
    }

    /// A private domain owns the lifetime of the exact root, not its
    /// backing record. The caller preflights the actual typed supply and
    /// the receiving position before publishing the joint delivery.
    pub(in crate::basis) fn issue_private_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
        _seal: impl Private<Permit>,
    ) -> Result<PendLocator, Error> {
        self.install_private(held, receiver, permit)
    }

    pub(super) fn install_private(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
    ) -> Result<PendLocator, Error> {
        receiver.check::<Permit>(held)?;
        let (_, reference) = self.publish_record(held, &permit, Ancestry::Private)?;
        let original = reference.locator();
        receiver.install::<Permit>(held, HeldPend(reference));
        Ok(original)
    }

    #[inline(never)]
    pub(super) fn publish_record(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: &Permit,
        ancestry: Ancestry,
    ) -> Result<(StableKey<'static>, PendRef), Error> {
        let (locator, reference) = self
            .records
            .occupy_managed_held(held, ancestry, |ancestry, key| {
                let locator = PendLocator::pooled(&self.scope, key);
                Pend::new(locator, permit, ancestry)
            })
            .map_err(|(_, error)| Error::Pool(error))?;
        Ok((
            locator.key(),
            PendRef(reference.project(|record| &record.node)),
        ))
    }

    /// Discover a derived record from the original directory. Root
    /// retirement remains the responsibility of the actual issuing object.
    /// Each call examines at most the supplied bounded number of positions.
    pub fn discover_child(
        &'static self,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<Permit>, Error> {
        self.discover(cursor, budget, |ancestry, _| ancestry.parent().is_some())
    }

    /// Only an original publishing/return owner supplies this exact Origin.
    /// Its old root remains discoverable after a settled revocation removes
    /// the active root index entry, without granting distribution authority.
    pub(in crate::basis) fn discover_root(
        &'static self,
        origin: RootRef,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<Permit>, Error> {
        self.discover(cursor, budget, |ancestry, _| {
            ancestry.origin() == Some(origin)
        })
    }

    fn discover(
        &'static self,
        cursor: &mut RecordCursor,
        budget: usize,
        mut select: impl FnMut(&Ancestry, StablePhase) -> bool,
    ) -> Result<RecordDiscovery<Permit>, Error> {
        let discovered = self
            .records
            .discover_managed(&mut cursor.0, budget, |record, phase| {
                record.node.locator.belongs_to(&self.scope) && select(&record.node.ancestry, phase)
            })
            .map_err(lookup_error)?;
        Ok(match discovered {
            ManagedDiscovery::Found(key) => {
                RecordDiscovery::Found(PooledRecord { supply: self, key })
            }
            ManagedDiscovery::More => RecordDiscovery::More,
            ManagedDiscovery::End => RecordDiscovery::End,
        })
    }

    /// Advance at most one candidate per bounded directory discovery.
    /// Live indexed branches are skipped; detached children and exhausted
    /// leaves may be retired. Recheck all domain conditions in detach_key.
    /// The cursor advances past blocked candidates so another pass can retry.
    pub fn advance_child_reclamation(
        &'static self,
        cursor: &mut RecordCursor,
        budget: usize,
        mode: TurnMode,
    ) -> Result<RetirementProgress, Error> {
        let child = match self.discover_child(cursor, budget)? {
            RecordDiscovery::Found(child) => child,
            RecordDiscovery::More => return Ok(RetirementProgress::More),
            RecordDiscovery::End => return Ok(RetirementProgress::End),
        };
        let phase = self
            .records
            .inspect_managed(child.key, |_, phase| phase)
            .map_err(lookup_error)?;
        if phase == StablePhase::Published
            && !child.locator().inspect(|node| {
                Ok(node.detached_parent().is_some()
                    || (node.holding_count() == 0 && node.can_reclaim()))
            })?
        {
            return Ok(RetirementProgress::More);
        }
        let id = child.pend_id();
        child.reclaim(mode)?;
        Ok(RetirementProgress::Reclaimed(id))
    }

    /// Recover a previously accepted typed return even if its original
    /// issuer or discovery receipt no longer exists. Detachment already
    /// settled the domain relationship; this pass cannot close a live grant.
    pub fn advance_detached_reclamation(
        &'static self,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RetirementProgress, Error> {
        let record =
            match self.discover(cursor, budget, |_, phase| phase == StablePhase::Detached)? {
                RecordDiscovery::Found(record) => record,
                RecordDiscovery::More => return Ok(RetirementProgress::More),
                RecordDiscovery::End => return Ok(RetirementProgress::End),
            };
        let id = record.pend_id();
        let original = self
            .records
            .take_managed(record.key)
            .map_err(lookup_error)?;
        drop(original);
        Ok(RetirementProgress::Reclaimed(id))
    }

    /// End lookup and settle the original relationship together. The base
    /// and the pending return stay in the actual typed Pool on any refusal.
    pub(super) fn detach_key(
        &'static self,
        key: StableKey<'static>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (target, parent, origin, phase) = self
            .records
            .inspect_managed(key, |record, phase| {
                (
                    record.node.locator,
                    record.node.ancestry.parent(),
                    record.node.ancestry.origin(),
                    phase,
                )
            })
            .map_err(lookup_error)?;
        if !target.belongs_to(&self.scope) {
            return Err(Error::Receiver);
        }
        if phase == StablePhase::Detached {
            return Ok(());
        }
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 2];
        let mut plan = work.plan_with_pins(&mut pins);
        target.plan(&mut plan)?;
        let _ = self.records.plan(&mut plan);
        if let Some(parent) = parent {
            parent.plan(&mut plan)?;
            parent.plan_edges(&mut plan);
        }
        if let Some(origin) = origin {
            origin.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let node = target.get(held)?;
            if node.holding_count() != 0 {
                return Err(Error::Installed);
            }
            if !node.can_reclaim() {
                return Err(Error::References);
            }
            if node.parent() != parent || node.origin() != origin {
                return Err(Error::Receiver);
            }
            let parent = node.retirement_parent();
            if let Some(parent) = parent {
                parent.check_reclaim(held, target)?;
            }
            if let Some(origin) = origin {
                origin.check_reclaim(held)?;
            }
            self.records
                .detach_managed_held::<()>(held, key, None)
                .map_err(lookup_error)?;
            if let Some(parent) = parent {
                parent.finish_reclaim(held, target);
            }
            if let Some(origin) = origin {
                origin.release_root(held, target);
            }
            Ok(())
        })?
    }

    #[inline(never)]
    fn reclaim_key(&'static self, key: StableKey<'static>, mode: TurnMode) -> Result<(), Error> {
        self.detach_key(key, mode)?;
        // The original Node and its plan pin have left the joint Turn.
        let record = self.records.take_managed(key).map_err(lookup_error)?;
        drop(record);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/shared_supply.rs"]
mod tests;

impl RootRef {
    /// Issue one independently admitted root into the actual consenting owner.
    /// The receiving owner cannot omit the original Origin index.
    pub(in crate::basis) fn issue_received<Permit: Copy + Send + Sync>(
        self,
        held: &mut TurnAccess<'_>,
        supply: &'static PendPool<Permit>,
        receiver: PreparedPosition,
        permit: Permit,
        _issuer: impl Issue<Permit>,
        _receiver: impl Receive,
    ) -> Result<RootReceipt<Permit>, Error> {
        self.issue_with(held, |held| {
            let receipt = supply.issue_root_receipt(held, receiver, permit, self)?;
            Ok((receipt.holding(), receipt))
        })
    }
}
