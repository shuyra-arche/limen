//! Shared record supply and bounded recovery of actual pooled branches.

use crate::metal::{
    memory::allocator::treaty::pool::{ManagedCursor, ManagedDiscovery, StableKey, StablePhase},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    BranchRevoker, Error, HoldingAccess, PendId, PendLocator, PendPool, PreparedPosition, RecordSlot,
    Sweep,
    branch::{self, Ancestry},
    location::lookup_error,
    record::Pend,
    reference::PendRef,
};

/// The actual supply of a newly derived record, separate from its receive
/// position. The shared Pool requires no per-record receiving receipt.
pub enum DerivationSupply<Permit: 'static> {
    Record(&'static RecordSlot<Permit>),
    Pool(&'static PendPool<Permit>),
}

impl<Permit: Copy + Send + Sync> DerivationSupply<Permit> {
    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Record(record) => record.plan_publication(plan),
            Self::Pool(pool) => pool.plan_publication(plan),
        }
    }

    pub(in crate::basis) fn derive(
        self,
        source: HoldingAccess<Permit>,
        held: &mut TurnAccess<'_>,
        receiver: PreparedPosition,
        narrowed: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        match self {
            Self::Record(record) => super::derive(source, held, record, receiver, narrowed),
            Self::Pool(pool) => branch::derive_with(
                source,
                held,
                receiver,
                narrowed,
                Some(pool.scope.edge_pool()),
                |held, permit, ancestry| {
                    pool.publish_record(held, &permit, ancestry)
                        .map(|(_, reference)| reference)
                },
            ),
        }
    }
}

/// A bounded pass through the actual shared supply, not a retained object.
#[derive(Default)]
pub struct ChildCursor(ManagedCursor);

pub enum ChildDiscovery<Permit: 'static> {
    Found(ChildRecord<Permit>),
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
pub struct ChildRecord<Permit: 'static> {
    supply: &'static PendPool<Permit>,
    key: StableKey<'static>,
}

impl<Permit: Copy + Send + Sync> ChildRecord<Permit> {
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
            PendRef::Pooled(reference.project(|record| &record.node)),
        ))
    }

    /// Discover a derived record from the original directory. Root
    /// retirement remains the responsibility of the actual issuing object.
    /// Each call examines at most the supplied bounded number of positions.
    pub fn discover_child(
        &'static self,
        cursor: &mut ChildCursor,
        budget: usize,
    ) -> Result<ChildDiscovery<Permit>, Error> {
        let discovered = self
            .records
            .discover_managed(&mut cursor.0, budget, |record, _| {
                record.node.locator.belongs_to(&self.scope)
                    && record.node.ancestry.parent().is_some()
            })
            .map_err(lookup_error)?;
        Ok(match discovered {
            ManagedDiscovery::Found(key) => ChildDiscovery::Found(ChildRecord {
                supply: self,
                key,
            }),
            ManagedDiscovery::More => ChildDiscovery::More,
            ManagedDiscovery::End => ChildDiscovery::End,
        })
    }

    /// Advance at most one candidate per bounded directory discovery.
    /// Live indexed branches are skipped; detached children and exhausted
    /// leaves may be retired. Recheck all domain conditions in detach_key.
    /// The cursor advances past blocked candidates so another pass can retry.
    pub fn advance_child_reclamation(
        &'static self,
        cursor: &mut ChildCursor,
        budget: usize,
        mode: TurnMode,
    ) -> Result<RetirementProgress, Error> {
        let child = match self.discover_child(cursor, budget)? {
            ChildDiscovery::Found(child) => child,
            ChildDiscovery::More => return Ok(RetirementProgress::More),
            ChildDiscovery::End => return Ok(RetirementProgress::End),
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
                .detach_managed_held(held, key)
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
