//! Permanently supplied authority and independently reusable receiving positions.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
mod index;
use index::Index;
mod holding;
#[cfg(any(limen_cooperative, test))]
use holding::HeldPend;
#[cfg(all(not(limen_cooperative), test))]
use holding::Installation;
#[cfg(limen_cooperative)]
pub(in crate::basis) use holding::{
    ErasedHoldingRef, HoldingPosition, Installation, PositionAccess, PositionRef,
};
#[cfg(not(limen_cooperative))]
use holding::{HoldingPosition, PositionRef};
use holding::{PendRef, PendStorage};
#[cfg(any(limen_cooperative, test))]
mod revocation;
#[cfg(test)]
#[path = "../../../../tests/basis/pend/root.rs"]
mod tests;
#[cfg(any(limen_cooperative, test))]
pub(crate) use revocation::{Discovery, Registration, UseTarget};

use super::{Admission, Error, Pend};
#[cfg(limen_cooperative)]
use crate::metal::memory::allocator::treaty::pool::{Occupied, Pool, Reservation};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

/// Maximum number of branch records in an admission chain.
pub(crate) const MAX_DEPTH: usize = 4;
const CHILDREN: usize = 4;
const REFERENCE_LIMIT: usize = 64;

struct Branch {
    admission: Admission,
    parent: Option<BranchRef>,
    children: Index<BranchRef, CHILDREN>,
    #[cfg(any(limen_cooperative, test))]
    child_after: u64,
    #[cfg(any(limen_cooperative, test))]
    uses: Index<UseTarget, 4>,
    #[cfg(any(limen_cooperative, test))]
    use_after: u64,
    #[cfg(any(limen_cooperative, test))]
    schedule: revocation::Schedule,
}

impl Branch {
    const OPEN: Self = Self {
        admission: Admission::Open,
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
    };

    fn check_open(&self) -> Result<(), Error> {
        match self.admission {
            Admission::Open => Ok(()),
            Admission::Shut => Err(Error::Revoked),
        }
    }

    fn is_settled(&self) -> bool {
        if !self.children.is_empty() {
            return false;
        }
        #[cfg(any(limen_cooperative, test))]
        if !self.uses.is_empty() {
            return false;
        }
        true
    }
}

enum Ledger<Permit: 'static> {
    Resident(Option<Pend<Permit>>),
    #[cfg(limen_cooperative)]
    Pooled {
        record: Option<Occupied<'static, 'static, Pend<Permit>>>,
        preparing: Option<Reservation<'static, 'static, Pend<Permit>>>,
    },
}

impl<Permit> Ledger<Permit> {
    fn get(&self) -> Option<&Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_ref(),
            #[cfg(limen_cooperative)]
            Self::Pooled { record, .. } => record.as_ref().map(Occupied::get),
        }
    }

    fn get_mut(&mut self) -> Option<&mut Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_mut(),
            #[cfg(limen_cooperative)]
            Self::Pooled { record, .. } => record.as_mut().map(Occupied::get_mut),
        }
    }
}

struct Slot<Permit: 'static> {
    holding: HoldingPosition,
    generation: Option<Generation>,
    ledger: Ledger<Permit>,
    branch: Branch,
}

impl<Permit: Copy> Slot<Permit> {
    fn pend(&self, generation: Generation) -> Result<&Pend<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.ledger.get().ok_or(Error::Receiver)
    }

    fn pend_mut(&mut self, generation: Generation) -> Result<&mut Pend<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.ledger.get_mut().ok_or(Error::Receiver)
    }

    fn ready_to_reclaim(&self, generation: Generation, references: usize) -> Result<(), Error> {
        if self.pend(generation)?.is_held() {
            return Err(Error::Installed);
        }
        if references != 0 || !self.branch.is_settled() {
            return Err(Error::References);
        }
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    fn next_root(&self, references: usize) -> Result<Generation, Error> {
        if let Some(generation) = self.generation {
            if self.ledger.get().is_some() {
                self.ready_to_reclaim(generation, references)?;
                #[cfg(limen_cooperative)]
                if matches!(self.ledger, Ledger::Pooled { .. }) {
                    return Err(Error::Installed);
                }
                if self.branch.parent.is_some() {
                    return Err(Error::References);
                }
            }
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }
}

/// The kernel supplies this position before issuance. Its one local authority
/// record and one receiving position have distinct generations and may refer
/// to different roots. The Turn remains resident across reuse of either.
pub struct RootSlot<Permit: 'static>(
    TurnLock<Slot<Permit>>,
    AtomicUsize,
    #[cfg(limen_cooperative)] Option<&'static Pool<'static, Pend<Permit>>>,
);

impl<Permit: Copy> RootSlot<Permit> {
    pub const fn new() -> Self {
        Self(
            TurnLock::new(Slot {
                holding: HoldingPosition::EMPTY,
                generation: None,
                ledger: Ledger::Resident(None),
                branch: Branch::OPEN,
            }),
            AtomicUsize::new(0),
            #[cfg(limen_cooperative)]
            None,
        )
    }

    /// Supply an anchored identity position whose typed ledger is charged
    /// to the original Pool. The anchor and the Pool directory must outlive
    /// all published generations and their borrows.
    #[cfg(limen_cooperative)]
    pub const fn with_pool(pool: &'static Pool<'static, Pend<Permit>>) -> Self
    where
        Permit: Send + Sync,
    {
        Self(
            TurnLock::new(Slot {
                holding: HoldingPosition::EMPTY,
                generation: None,
                ledger: Ledger::Pooled {
                    record: None,
                    preparing: None,
                },
                branch: Branch::OPEN,
            }),
            AtomicUsize::new(0),
            Some(pool),
        )
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
        if let Some(pool) = self.2 {
            let _ = pool.plan(plan);
        }
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        // On overflow, Turn fails acquisition before running the commit.
        let _ = plan.insert(&self.0);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn check_publication(&'static self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        slot.holding.next_generation()?;
        slot.next_root(self.1.load(Ordering::Acquire))?;
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(RootHolding<Permit>, RootRevoker), Error>
    where
        Permit: Send,
    {
        self.publish_root(held, permit, None)
    }

    #[cfg(any(limen_cooperative, test))]
    fn publish_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
        parent: Option<BranchRef>,
    ) -> Result<(RootHolding<Permit>, RootRevoker), Error>
    where
        Permit: Send,
    {
        let receiver = PositionRef::new(self, None, 0).prepare(held)?;
        let target = self.publish_authority(held, permit, parent)?;
        let holding = receiver.install(held, HeldPend(target));
        Ok((
            holding,
            RootRevoker {
                target: target.0,
                // The trusted issuer explicitly grants self-revocation.
                authority: target.0,
            },
        ))
    }

    #[cfg(any(limen_cooperative, test))]
    fn publish_authority(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
        parent: Option<BranchRef>,
    ) -> Result<PendRef, Error>
    where
        Permit: Send,
    {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        let generation = slot.next_root(self.1.load(Ordering::Acquire))?;
        #[cfg(limen_cooperative)]
        if let Some(pool) = self.2 {
            pool.reserve_held(held, &self.0, |slot| {
                let Ledger::Pooled { preparing, .. } = &mut slot.ledger else {
                    unreachable!("original pooled ledger");
                };
                preparing
            })
            .map_err(Error::Pool)?;
            let slot = held.access(&self.0).expect("protected ledger preparation");
            let Ledger::Pooled { preparing, .. } = &mut slot.ledger else {
                unreachable!("original pooled ledger");
            };
            let prepared = preparing
                .take()
                .expect("original reservation")
                .initialize(Pend::held(permit));
            assert!(
                prepared
                    .publish_held(held, &self.0, |slot| {
                        let Ledger::Pooled { record, .. } = &mut slot.ledger else {
                            unreachable!("original pooled ledger");
                        };
                        record
                    })
                    .is_ok()
            );
        }
        let slot = held.access(&self.0).expect("protected root");
        match &mut slot.ledger {
            Ledger::Resident(record) => *record = Some(Pend::held(permit)),
            #[cfg(limen_cooperative)]
            Ledger::Pooled { .. } => {}
        }
        slot.generation = Some(generation);
        slot.branch = Branch {
            parent,
            ..Branch::OPEN
        };
        Ok(PendRef(BranchRef {
            storage: self,
            generation,
            depth: parent.map_or(1, |parent| parent.depth + 1),
        }))
    }

    /// Reclaim just the supplied record. Its holding position can be serving
    /// another root. An exhausted leaf may still need to detach its edge
    /// when ordinary retirement beats the parent's revocation sweep.
    pub fn reclaim(&'static self, original: BranchId, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send,
    {
        if original.position != ptr::from_ref(self).addr() {
            return Err(Error::Receiver);
        }
        let generation = original.generation;
        let parent = self.0.acquire(|state| {
            state.ready_to_reclaim(generation, self.1.load(Ordering::Acquire))?;
            Ok::<_, Error>(state.branch.parent)
        })??;
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        #[cfg(limen_cooperative)]
        if let Some(pool) = self.2 {
            let _ = pool.plan(&mut plan);
        }
        if let Some(parent) = parent {
            parent.plan(&mut plan);
        }
        plan.acquire(mode, |held| self.reclaim_locked(held, generation, parent))?
    }

    fn reclaim_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        parent: Option<BranchRef>,
    ) -> Result<(), Error>
    where
        Permit: Send,
    {
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        state.ready_to_reclaim(generation, self.1.load(Ordering::Acquire))?;
        if state.branch.parent != parent {
            return Err(Error::Receiver);
        }
        let target = BranchRef {
            storage: self,
            generation,
            depth: 1,
        };
        if let Some(parent) = parent
            && !parent.get(held)?.children.has(target)
        {
            return Err(Error::Receiver);
        }

        let slot = held.access(&self.0).expect("original protected record");
        match &mut slot.ledger {
            Ledger::Resident(record) => *record = None,
            #[cfg(limen_cooperative)]
            Ledger::Pooled { record, .. } => {
                let original = record.take().expect("checked pooled ledger");
                if let Err((original, error)) = original.release_trivial_held(held) {
                    let slot = held.access(&self.0).expect("protected pooled ledger");
                    let Ledger::Pooled { record, .. } = &mut slot.ledger else {
                        unreachable!("original pooled ledger");
                    };
                    *record = Some(original);
                    return Err(Error::Pool(error));
                }
            }
        }
        if let Some(parent) = parent {
            let original = parent.get(held).expect("checked parent");
            assert!(original.children.remove(target));
        }
        let state = held.access(&self.0).expect("original protected record");
        state.branch.parent = None;
        Ok(())
    }
}

impl<Permit: Copy> Default for RootSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

/// Identity of the permission and holding ledger, independent of local slots.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PendId {
    position: usize,
    generation: Generation,
}

/// Identity of a branch within its supplied resident record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchId {
    position: usize,
    generation: Generation,
}

/// The storage is permanent and the generation is checked in every protected
/// access. The locator and all branch topology are independent of Permit.
#[derive(Clone, Copy)]
struct BranchRef {
    storage: &'static dyn PendStorage,
    generation: Generation,
    depth: u8,
}

impl PartialEq for BranchRef {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for BranchRef {}

impl BranchRef {
    fn id(self) -> BranchId {
        BranchId {
            position: ptr::from_ref(self.storage).addr(),
            generation: self.generation,
        }
    }

    fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
    }

    fn get<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Branch, Error> {
        self.storage.branch(held, self.generation)
    }

    fn plan_chain(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let mut current = self;
        for _ in 1..self.depth {
            current.plan(plan);
            current = current
                .storage
                .parent(current.generation)?
                .ok_or(Error::Receiver)?;
        }
        current.plan(plan);
        Ok(())
    }

    fn check_chain(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let mut current = Some(self);
        for _ in 0..self.depth {
            let branch = current.ok_or(Error::Receiver)?.get(held)?;
            branch.check_open()?;
            current = branch.parent;
        }
        if current.is_some() {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

/// Observation of the exact original holding position, including which
/// authority it installed. It carries no new operating or revocation right.
pub struct RootRef<Permit: 'static> {
    slot: PositionRef,
    generation: Generation,
    pend: PendRef,
    permit: core::marker::PhantomData<fn() -> Permit>,
}

impl<Permit> Clone for RootRef<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for RootRef<Permit> {}

impl<Permit> PartialEq for RootRef<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.slot == other.slot && self.generation == other.generation && self.pend == other.pend
    }
}

impl<Permit> Eq for RootRef<Permit> {}

impl<Permit: Copy> RootRef<Permit> {
    pub fn pend_id(self) -> PendId {
        let id = self.pend.0.id();
        PendId {
            position: id.position,
            generation: id.generation,
        }
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.slot.plan(plan);
        self.pend.0.plan_chain(plan)
    }

    fn check_holding(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let installed = self.slot.get(held, self.generation)?;
        if installed != self.pend {
            return Err(Error::Exhausted);
        }
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.check_holding(held)?;
        self.pend.0.check_chain(held)?;
        self.pend.ledger::<Permit>(held)?.resolve()
    }
}

#[cfg(any(limen_cooperative, test))]
pub(crate) enum DeliveryMode {
    Share,
    Transfer,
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
        self.0.pend.0.id()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.plan(plan)
    }

    pub(crate) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.slot.plan(plan);
        self.0.pend.0.plan(plan);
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
        mode: DeliveryMode,
    ) -> Result<Self, Error>
    where
        Permit: Send,
    {
        let receiver = PositionRef::new(receiver, None, 0).prepare(held)?;
        self.deliver_to(held, receiver, mode)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn deliver_to(
        self,
        held: &mut TurnAccess<'_>,
        receiver: Installation,
        mode: DeliveryMode,
    ) -> Result<Self, Error> {
        self.resolve(held)?;
        let pend = self.0.pend;
        let holding = match mode {
            DeliveryMode::Transfer => self.0.slot.take(held),
            DeliveryMode::Share => {
                pend.ledger::<Permit>(held)?.share()?;
                HeldPend(pend)
            }
        };
        Ok(receiver.install(held, holding))
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn derive(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static RootSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(Self, RootRevoker), Error>
    where
        Permit: Send,
    {
        let destination = PositionRef::new(receiver, None, 0).prepare(held)?;
        self.derive_into(held, receiver, destination, narrowed)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn derive_into(
        self,
        held: &mut TurnAccess<'_>,
        storage: &'static RootSlot<Permit>,
        receiver: Installation,
        narrowed: Permit,
    ) -> Result<(Self, RootRevoker), Error>
    where
        Permit: Send,
    {
        self.resolve(held)?;
        let parent = self.0.pend.0;
        if usize::from(parent.depth) == MAX_DEPTH {
            return Err(Error::Capacity);
        }
        let index = parent.get(held)?.children.prepare()?;
        let child = storage.publish_authority(held, narrowed, Some(parent))?;
        parent
            .get(held)
            .expect("checked parent")
            .children
            .insert(index, child.0);
        Ok((
            receiver.install(held, HeldPend(child)),
            RootRevoker {
                target: child.0,
                authority: parent,
            },
        ))
    }

    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.check_holding(held)?;
        self.0.slot.get(held, self.0.generation)?.consume(held)?;
        let _settled = self.0.slot.take(held);
        Ok(())
    }

    pub fn release(self) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan_release(&mut plan);
        plan.acquire(TurnMode::Fast, |held| self.release_locked(held))?
    }

    /// Retain the original storage for a scoped observation. The borrow is
    /// returned on scope exit and cannot escape. An unsafe stack-abandonment
    /// entry must not cover this scope.
    pub fn with_borrow<R>(
        self,
        mode: TurnMode,
        observe: impl FnOnce(&RootBorrow) -> R,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.0.slot.plan(&mut plan);
        let original = self.0.pend.0;
        original.plan(&mut plan);
        let borrow = plan.acquire(mode, |held| {
            self.0.check_holding(held)?;
            original.get(held)?;
            let references = original.storage.references();
            if references.load(Ordering::Relaxed) == REFERENCE_LIMIT {
                return Err(Error::References);
            }
            references.fetch_add(1, Ordering::Relaxed);
            Ok(RootBorrow(original))
        })??;
        Ok(observe(&borrow))
    }
}

/// Storage retention limited to the scope of `RootHolding::with_borrow`.
pub struct RootBorrow(BranchRef);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RootObservation {
    pub holdings: usize,
    pub revoked: bool,
}

impl RootBorrow {
    pub fn observe(&self) -> Result<RootObservation, Error> {
        self.0.storage.observe(self.0.generation)
    }
}

impl Drop for RootBorrow {
    fn drop(&mut self) {
        self.0.storage.references().fetch_sub(1, Ordering::Release);
    }
}

/// The target and the branch that qualifies the original revoker.
pub struct RootRevoker {
    target: BranchRef,
    authority: BranchRef,
}

/// Exact locator for an admitted revocation. Recovered from the original
/// branch record, it can advance settlement without fresh revoke authority.
pub struct Revocation(BranchRef);

impl Revocation {
    pub fn branch_id(&self) -> BranchId {
        self.0.id()
    }
}

impl RootRevoker {
    pub fn branch_id(&self) -> BranchId {
        self.target.id()
    }

    pub fn revoke(&self) -> Result<Revocation, Error> {
        if self.target.storage.is_shut(self.target.generation)? {
            return Ok(Revocation(self.target));
        }
        let mut work = TurnWorkspace::<{ MAX_DEPTH + 1 }>::new();
        let mut plan = work.plan();
        self.target.plan(&mut plan);
        self.authority.plan_chain(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            if self.target.get(held)?.check_open().is_ok() {
                self.authority.check_chain(held)?;
                self.target.get(held)?.admission = Admission::Shut;
            }
            Ok(Revocation(self.target))
        })?
    }
}
