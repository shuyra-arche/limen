//! Permanently supplied authority and independently reusable receiving positions.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
mod index;
use index::Index;
#[cfg(limen_cooperative)]
mod local;
#[cfg(limen_cooperative)]
pub(super) use local::{LocalHolding, LocalReceiver};
#[cfg(any(limen_cooperative, test))]
mod revocation;
#[cfg(test)]
#[path = "../../../../tests/basis/pend/root.rs"]
mod tests;
#[cfg(any(limen_cooperative, test))]
pub(crate) use revocation::{Discovery, Registration, UseTarget};

use super::{Error, ResidentRoot};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

/// Maximum number of branch records in an admission chain.
pub(crate) const MAX_DEPTH: usize = 4;
const CHILDREN: usize = 4;
const REFERENCE_LIMIT: usize = 64;

struct Record<Permit: 'static> {
    root: ResidentRoot<Permit>,
    parent: Option<Authority<Permit>>,
    children: Index<Authority<Permit>, CHILDREN>,
    #[cfg(any(limen_cooperative, test))]
    child_after: u64,
    #[cfg(any(limen_cooperative, test))]
    uses: Index<UseTarget, 4>,
    #[cfg(any(limen_cooperative, test))]
    use_after: u64,
    #[cfg(any(limen_cooperative, test))]
    schedule: revocation::Schedule,
}

impl<Permit: Copy> Record<Permit> {
    fn ready_to_reclaim(&self, generation: Generation, references: usize) -> Result<(), Error> {
        if self.root.get(generation)?.is_held() {
            return Err(Error::Installed);
        }
        if references != 0 || !self.children.is_empty() {
            return Err(Error::References);
        }
        #[cfg(any(limen_cooperative, test))]
        if !self.uses.is_empty() {
            return Err(Error::References);
        }
        Ok(())
    }
}

struct Slot<Permit: 'static> {
    generation: Option<Generation>,
    holding: Option<Authority<Permit>>,
    record: Record<Permit>,
}

impl<Permit: Copy> Slot<Permit> {
    #[cfg(any(limen_cooperative, test))]
    fn next_holding(&self) -> Result<Generation, Error> {
        if self.holding.is_some() {
            return Err(Error::Installed);
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }

    #[cfg(any(limen_cooperative, test))]
    fn next_root(&self, references: usize) -> Result<Generation, Error> {
        if let Some(generation) = self.record.root.generation {
            if self.record.root.record.is_some() {
                self.record.ready_to_reclaim(generation, references)?;
                if self.record.parent.is_some() {
                    return Err(Error::References);
                }
            }
        }
        self.record.root.next_publication()
    }
}

/// The kernel supplies this position before issuance. Its one local authority
/// record and one receiving position have distinct generations and may refer
/// to different roots. The Turn remains resident across reuse of either.
pub struct RootSlot<Permit: 'static>(TurnLock<Slot<Permit>>, AtomicUsize);

impl<Permit: Copy> RootSlot<Permit> {
    pub const fn new() -> Self {
        Self(
            TurnLock::new(Slot {
                generation: None,
                holding: None,
                record: Record {
                    root: ResidentRoot::EMPTY,
                    parent: None,
                    children: Index::new(),
                    #[cfg(any(limen_cooperative, test))]
                    child_after: 0,
                    #[cfg(any(limen_cooperative, test))]
                    uses: Index::new(),
                    #[cfg(any(limen_cooperative, test))]
                    use_after: 0,
                    #[cfg(any(limen_cooperative, test))]
                    schedule: revocation::Schedule::NEW,
                },
            }),
            AtomicUsize::new(0),
        )
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        // On overflow, Turn fails acquisition before running the commit.
        let _ = plan.insert(&self.0);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn check_publication(&'static self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        slot.next_holding()?;
        slot.next_root(self.1.load(Ordering::Acquire))?;
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(RootHolding<Permit>, RootRevoker<Permit>), Error> {
        self.publish_root(held, permit, None)
    }

    #[cfg(any(limen_cooperative, test))]
    fn publish_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
        parent: Option<Authority<Permit>>,
    ) -> Result<(RootHolding<Permit>, RootRevoker<Permit>), Error> {
        let generation = self.next_holding(held)?;
        let target = self.publish_authority(held, permit, parent)?;
        let holding = self.install(held, generation, target);
        Ok((
            holding,
            RootRevoker {
                target,
                // The trusted issuer explicitly grants self-revocation.
                authority: target,
            },
        ))
    }

    #[cfg(any(limen_cooperative, test))]
    fn next_holding(&self, held: &mut TurnAccess<'_>) -> Result<Generation, Error> {
        held.access(&self.0)
            .ok_or(Error::Protection)?
            .next_holding()
    }

    #[cfg(any(limen_cooperative, test))]
    fn publish_authority(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
        parent: Option<Authority<Permit>>,
    ) -> Result<Authority<Permit>, Error> {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        let root_id = slot.next_root(self.1.load(Ordering::Acquire))?;
        let target = Authority {
            position: self,
            generation: root_id,
            depth: parent.map_or(1, |parent| parent.depth + 1),
        };
        slot.record.root.publish(root_id, permit);
        slot.record.parent = parent;
        slot.record.children = Index::new();
        #[cfg(any(limen_cooperative, test))]
        {
            slot.record.child_after = 0;
            slot.record.uses = Index::new();
            slot.record.use_after = 0;
            slot.record.schedule = revocation::Schedule::NEW;
        }
        Ok(target)
    }

    #[cfg(any(limen_cooperative, test))]
    fn install(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        authority: Authority<Permit>,
    ) -> RootHolding<Permit> {
        let slot = held.access(&self.0).expect("preflighted receiver");
        slot.generation = Some(generation);
        slot.holding = Some(authority);
        RootHolding(RootRef {
            slot: HoldingSlot::Root(self),
            generation,
            authority,
        })
    }

    /// Reclaim just the supplied record. Its holding position can be serving
    /// another root. A derived branch unlinks from its original parent in the
    /// same commit, after its own holdings, references and edges have ended.
    pub fn reclaim(&'static self, original: BranchId, mode: TurnMode) -> Result<(), Error> {
        if original.position != ptr::from_ref(self).addr() {
            return Err(Error::Receiver);
        }
        let generation = original.generation;
        let parent = self.0.acquire(|state| {
            state
                .record
                .ready_to_reclaim(generation, self.1.load(Ordering::Acquire))?;
            Ok::<_, Error>(state.record.parent)
        })??;
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        if let Some(parent) = parent {
            parent.position.plan(&mut plan);
        }
        plan.acquire(mode, |held| self.reclaim_locked(held, generation, parent))?
    }

    fn reclaim_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        parent: Option<Authority<Permit>>,
    ) -> Result<(), Error> {
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        state
            .record
            .ready_to_reclaim(generation, self.1.load(Ordering::Acquire))?;
        if state.record.parent != parent {
            return Err(Error::Receiver);
        }
        if let Some(parent) = parent {
            let original = parent.record(held)?;
            if !original.children.remove(Authority {
                position: self,
                generation,
                depth: parent.depth + 1,
            }) {
                return Err(Error::Receiver);
            }
        }
        let state = held.access(&self.0).expect("original protected record");
        state.record.root.record = None;
        state.record.parent = None;
        Ok(())
    }
}

impl<Permit: Copy> Default for RootSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

/// A weak, exact locator. The permanent position makes its Turn address
/// stable; lookup checks the generation before it can see a reused record.
struct Authority<Permit: 'static> {
    position: &'static RootSlot<Permit>,
    generation: Generation,
    depth: u8,
}

impl<Permit> Copy for Authority<Permit> {}

impl<Permit> Clone for Authority<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> PartialEq for Authority<Permit> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.position, other.position) && self.generation == other.generation
    }
}

impl<Permit> Eq for Authority<Permit> {}

/// Identity of the permission and holding ledger, independent of local slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendId {
    position: usize,
    generation: Generation,
}

/// Identity of the original branch within its supplied resident record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchId {
    position: usize,
    generation: Generation,
}

impl<Permit: Copy> Authority<Permit> {
    fn branch_id(self) -> BranchId {
        BranchId {
            position: ptr::from_ref(self.position).addr(),
            generation: self.generation,
        }
    }

    fn record<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Record<Permit>, Error> {
        let state = held.access(&self.position.0).ok_or(Error::Protection)?;
        state.record.root.get(self.generation)?;
        Ok(&mut state.record)
    }

    fn plan_chain(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let mut current = self;
        for _ in 1..self.depth {
            current.position.plan(plan);
            current = current.position.0.acquire(|state| {
                state.record.root.get(current.generation)?;
                state.record.parent.ok_or(Error::Receiver)
            })??;
        }
        current.position.plan(plan);
        Ok(())
    }

    fn check_chain(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let mut current = Some(self);
        for _ in 0..self.depth {
            let branch = current.ok_or(Error::Receiver)?;
            let record = branch.record(held)?;
            record.root.get(branch.generation)?.check_open()?;
            current = record.parent;
        }
        if current.is_some() {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

enum HoldingSlot<Permit: 'static> {
    #[cfg_attr(
        not(any(limen_cooperative, test)),
        expect(dead_code, reason = "root installation requires cooperative execution")
    )]
    Root(&'static RootSlot<Permit>),
    #[cfg(limen_cooperative)]
    Local(&'static LocalReceiver),
}

impl<Permit> Copy for HoldingSlot<Permit> {}

impl<Permit> Clone for HoldingSlot<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> PartialEq for HoldingSlot<Permit> {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Root(left), Self::Root(right)) => ptr::eq(left, right),
            #[cfg(limen_cooperative)]
            (Self::Local(left), Self::Local(right)) => ptr::eq(left, right),
            #[cfg(limen_cooperative)]
            _ => false,
        }
    }
}

impl<Permit: Copy> HoldingSlot<Permit> {
    fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        match self {
            Self::Root(root) => root.plan(plan),
            #[cfg(limen_cooperative)]
            Self::Local(receiver) => receiver.plan(plan),
        }
    }

    fn clear(self, held: &mut TurnAccess<'_>) {
        match self {
            Self::Root(root) => held.access(&root.0).expect("checked root holding").holding = None,
            #[cfg(limen_cooperative)]
            Self::Local(receiver) => receiver.clear(held),
        }
    }

    #[cfg(any(limen_cooperative, test))]
    fn next_holding(self, held: &mut TurnAccess<'_>) -> Result<Generation, Error> {
        match self {
            Self::Root(root) => root.next_holding(held),
            #[cfg(limen_cooperative)]
            Self::Local(receiver) => receiver.next_holding(held),
        }
    }

    #[cfg(any(limen_cooperative, test))]
    fn install(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        authority: Authority<Permit>,
    ) -> RootHolding<Permit>
    where
        Permit: Send,
    {
        match self {
            Self::Root(root) => root.install(held, generation, authority),
            #[cfg(limen_cooperative)]
            Self::Local(receiver) => receiver.install(held, generation, authority),
        }
    }
}

/// Observation of the exact original holding position, including which
/// authority it installed. It carries no new operating or revocation right.
pub struct RootRef<Permit: 'static> {
    slot: HoldingSlot<Permit>,
    generation: Generation,
    authority: Authority<Permit>,
}

impl<Permit> Clone for RootRef<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for RootRef<Permit> {}

impl<Permit> PartialEq for RootRef<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot
            && self.generation == other.generation
            && self.authority == other.authority
    }
}

impl<Permit> Eq for RootRef<Permit> {}

impl<Permit: Copy> RootRef<Permit> {
    pub fn pend_id(self) -> PendId {
        PendId {
            position: ptr::from_ref(self.authority.position).addr(),
            generation: self.authority.generation,
        }
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.slot.plan(plan);
        // A changed generation during discovery also fails final validation.
        let _ = self.authority.plan_chain(plan);
    }

    fn check_holding(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        match self.slot {
            HoldingSlot::Root(root) => {
                let slot = held.access(&root.0).ok_or(Error::Protection)?;
                if slot.generation != Some(self.generation) {
                    return Err(Error::Receiver);
                }
                if slot.holding != Some(self.authority) {
                    return Err(Error::Exhausted);
                }
                Ok(())
            }
            #[cfg(limen_cooperative)]
            HoldingSlot::Local(receiver) => receiver.check(held, self),
        }
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.check_holding(held)?;
        self.authority.check_chain(held)?;
        self.authority
            .record(held)?
            .root
            .get(self.authority.generation)?
            .resolve()
    }
}

/// Alias of an installed holding. Copying it leaves the holding ledger alone.
pub struct RootHolding<Permit: 'static>(RootRef<Permit>);

impl<Permit> Clone for RootHolding<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for RootHolding<Permit> {}

impl<Permit> PartialEq for RootHolding<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<Permit> Eq for RootHolding<Permit> {}

impl<Permit: Copy> RootHolding<Permit> {
    pub fn reference(self) -> RootRef<Permit> {
        self.0
    }

    pub fn pend_id(self) -> PendId {
        self.0.pend_id()
    }

    pub fn branch_id(self) -> BranchId {
        self.0.authority.branch_id()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.plan(plan);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.0.resolve(held)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn deliver(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static RootSlot<Permit>,
        transfer: bool,
    ) -> Result<Self, Error>
    where
        Permit: Send,
    {
        self.deliver_in(held, HoldingSlot::Root(receiver), transfer)
    }

    #[cfg(limen_cooperative)]
    pub(super) fn deliver_local(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static LocalReceiver,
        transfer: bool,
    ) -> Result<Self, Error>
    where
        Permit: Send,
    {
        self.deliver_in(held, HoldingSlot::Local(receiver), transfer)
    }

    #[cfg(any(limen_cooperative, test))]
    fn deliver_in(
        self,
        held: &mut TurnAccess<'_>,
        receiver: HoldingSlot<Permit>,
        transfer: bool,
    ) -> Result<Self, Error>
    where
        Permit: Send,
    {
        self.resolve(held)?;
        let generation = receiver.next_holding(held)?;
        let authority = self.0.authority;
        if transfer {
            self.0.slot.clear(held);
        } else {
            authority
                .record(held)?
                .root
                .get_mut(authority.generation)?
                .share()?;
        }
        Ok(receiver.install(held, generation, authority))
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn derive(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static RootSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(Self, RootRevoker<Permit>), Error>
    where
        Permit: Send,
    {
        self.derive_in(held, receiver, HoldingSlot::Root(receiver), narrowed)
    }

    #[cfg(limen_cooperative)]
    pub(super) fn derive_local(
        self,
        held: &mut TurnAccess<'_>,
        storage: &'static RootSlot<Permit>,
        receiver: &'static LocalReceiver,
        narrowed: Permit,
    ) -> Result<(Self, RootRevoker<Permit>), Error>
    where
        Permit: Send,
    {
        self.derive_in(held, storage, HoldingSlot::Local(receiver), narrowed)
    }

    #[cfg(any(limen_cooperative, test))]
    fn derive_in(
        self,
        held: &mut TurnAccess<'_>,
        storage: &'static RootSlot<Permit>,
        receiver: HoldingSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(Self, RootRevoker<Permit>), Error>
    where
        Permit: Send,
    {
        self.resolve(held)?;
        let parent = self.0.authority;
        if usize::from(parent.depth) == MAX_DEPTH {
            return Err(Error::Capacity);
        }
        let index = parent.record(held)?.children.prepare()?;
        let generation = receiver.next_holding(held)?;
        let child = storage.publish_authority(held, narrowed, Some(parent))?;
        parent
            .record(held)
            .expect("checked parent")
            .children
            .insert(index, child);
        Ok((
            receiver.install(held, generation, child),
            RootRevoker {
                target: child,
                authority: parent,
            },
        ))
    }

    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.check_holding(held)?;
        let authority = self.0.authority;
        authority
            .record(held)?
            .root
            .get_mut(authority.generation)?
            .consume()?;
        self.0.slot.clear(held);
        Ok(())
    }

    pub fn release(self) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.0.slot.plan(&mut plan);
        self.0.authority.position.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| self.release_locked(held))?
    }

    /// Retain the original storage for a scoped observation. The borrow is
    /// returned on scope exit and cannot escape. An unsafe stack-abandonment
    /// entry must not cover this scope.
    pub fn with_borrow<R>(
        self,
        mode: TurnMode,
        observe: impl FnOnce(&RootBorrow<Permit>) -> R,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.0.slot.plan(&mut plan);
        let original = self.0.authority;
        original.position.plan(&mut plan);
        let borrow = plan.acquire(mode, |held| {
            self.0.check_holding(held)?;
            original.record(held)?;
            if original.position.1.load(Ordering::Relaxed) == REFERENCE_LIMIT {
                return Err(Error::References);
            }
            original.position.1.fetch_add(1, Ordering::Relaxed);
            Ok(RootBorrow(original))
        })??;
        Ok(observe(&borrow))
    }
}

/// Observation limited to the scope of `RootHolding::with_borrow`.
pub struct RootBorrow<Permit: 'static>(Authority<Permit>);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RootObservation {
    pub holdings: usize,
    pub revoked: bool,
}

impl<Permit: Copy> RootBorrow<Permit> {
    pub fn observe(&self) -> Result<RootObservation, Error> {
        let authority = self.0;
        authority.position.0.acquire(|slot| {
            let root = slot.record.root.get(authority.generation)?;
            Ok(RootObservation {
                holdings: root.holding_count(),
                revoked: root.check_open() == Err(Error::Revoked),
            })
        })?
    }
}

impl<Permit> Drop for RootBorrow<Permit> {
    fn drop(&mut self) {
        self.0.position.1.fetch_sub(1, Ordering::Release);
    }
}

/// The exact target and the branch that qualifies the original revoker.
pub struct RootRevoker<Permit: 'static> {
    target: Authority<Permit>,
    authority: Authority<Permit>,
}

impl<Permit: Copy> RootRevoker<Permit> {
    pub fn branch_id(&self) -> BranchId {
        self.target.branch_id()
    }

    pub fn revoke(&self) -> Result<(), Error> {
        let mut work = TurnWorkspace::<{ MAX_DEPTH + 1 }>::new();
        let mut plan = work.plan();
        self.target.position.plan(&mut plan);
        self.authority.plan_chain(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            if self
                .target
                .record(held)?
                .root
                .get(self.target.generation)?
                .check_open()
                == Err(Error::Revoked)
            {
                return Ok(());
            }
            self.authority.check_chain(held)?;
            self.target
                .record(held)?
                .root
                .get_mut(self.target.generation)?
                .shut();
            Ok(())
        })?
    }
}
