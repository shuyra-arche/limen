//! Shared record supply and bounded recovery of actual pooled branches.

use crate::utils::{
    allocator::treaty::pool::{ManagedCursor, ManagedDiscovery, StableKey, StablePhase},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    BranchRevoker, Error, HoldingAccess, Pend, PendId, PendLocator, PendPool, PreparedPosition,
    RootRef, Sweep, dependency::Source, holding::Installed, location::lookup_error,
};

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
        PendLocator::pooled(self.supply.scope(), self.key)
    }

    pub fn pend_id(&self) -> PendId {
        self.locator().id()
    }

    pub fn resume_revocation(&self) -> Result<Option<Sweep>, Error> {
        let phase = self
            .supply
            .records()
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
        let _ = self.records().plan(plan);
    }

    /// Check all slots and publication numbers used by a single joint issue.
    /// Callers retain the actual pool Turn until the whole group is installed.
    pub(in crate::basis) fn check_publications(
        &self,
        held: &mut TurnAccess<'_>,
        count: usize,
    ) -> Result<(), Error> {
        self.records()
            .check_publications_held(held, count)
            .map_err(Error::Pool)
    }

    /// The producer has checked the receiver and any required reverse edge.
    /// Publication is the last fallible step. The original source determines
    /// the revoker's authority even if its discovery edge is later detached.
    pub(super) fn publish_dependency(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        permit: Permit,
        source: Source,
        attach: impl FnOnce(&mut TurnAccess<'_>, PendLocator),
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let parent = source.parent();
        let target = self.publish_record(held, &permit, source)?;
        attach(held, target);
        let holding = receiver.install(held, Installed(target));
        Ok((
            holding,
            BranchRevoker {
                target,
                authority: parent.unwrap_or(target),
            },
        ))
    }

    #[inline(never)]
    fn publish_record(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: &Permit,
        ancestry: Source,
    ) -> Result<PendLocator, Error> {
        let locator = self
            .records()
            .occupy_managed_held(held, ancestry, |ancestry, key| {
                let locator = PendLocator::pooled(self.scope(), key);
                Pend::new(locator, permit, ancestry)
            })
            .map_err(|(_, error)| Error::Pool(error))?;
        // The Node starts with its first holding credited. The Pool owns
        // the base until authorized detach.
        Ok(PendLocator::pooled(self.scope(), locator.key()))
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
        mut select: impl FnMut(&Source, StablePhase) -> bool,
    ) -> Result<RecordDiscovery<Permit>, Error> {
        let discovered = self
            .records()
            .discover_managed(&mut cursor.0, budget, |record, phase| {
                record.node.locator.belongs_to(self.scope()) && select(&record.node.ancestry, phase)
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
            .records()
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
            .records()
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
        let (target, source, phase) = self
            .records()
            .inspect_managed(key, |record, phase| {
                (record.node.locator, record.node.ancestry.topology(), phase)
            })
            .map_err(lookup_error)?;
        if !target.belongs_to(self.scope()) {
            return Err(Error::Receiver);
        }
        if phase == StablePhase::Detached {
            return Ok(());
        }
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 2];
        let mut plan = work.plan_with_pins(&mut pins);
        target.plan(&mut plan)?;
        let _ = self.records().plan(&mut plan);
        source.plan_retirement(&mut plan)?;
        plan.acquire(mode, |held| {
            let node = target.get(held)?;
            if node.holding_count() != 0 {
                return Err(Error::Installed);
            }
            if !node.can_reclaim() {
                return Err(Error::References);
            }
            if node.topology() != source {
                return Err(Error::Receiver);
            }
            let settlement = node.settlement();
            settlement.check_reclaim(held, target)?;
            self.records()
                .detach_managed_held(held, key)
                .map_err(lookup_error)?;
            settlement.finish_reclaim(held, target);
            Ok(())
        })?
    }

    #[inline(never)]
    fn reclaim_key(&'static self, key: StableKey<'static>, mode: TurnMode) -> Result<(), Error> {
        self.detach_key(key, mode)?;
        // The original Node and its plan pin have left the joint Turn.
        let record = self.records().take_managed(key).map_err(lookup_error)?;
        drop(record);
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/shared_supply.rs"]
mod tests;
