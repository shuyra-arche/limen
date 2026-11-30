//! Permanently supplied authority and independently reusable receiving positions.

use core::{
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
mod index;
use index::Index;
mod holding;
mod reference;
#[cfg(any(limen_cooperative, test))]
pub(crate) use holding::DeliveryMode;
#[cfg(any(limen_cooperative, test))]
use holding::HeldPend;
pub use holding::HoldingAccess;
#[cfg(limen_cooperative)]
pub(in crate::basis) use holding::{
    ErasedHoldingRef, HoldingPosition, Installation, PositionAccess, PositionRef,
};
#[cfg(not(limen_cooperative))]
use holding::{HoldingPosition, PositionRef};
use holding::{PendLocator, PendStorage};
pub use reference::{HoldingLocator, RecordObservation, StorageBorrow};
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

/// A direct or Cage installation position and its complete branch ancestry.
#[cfg(any(limen_cooperative, test))]
pub(crate) const HOLDING_TURNS: usize = 1 + MAX_DEPTH;
const CHILDREN: usize = 4;
const REFERENCE_LIMIT: usize = 64;

#[derive(Clone, Copy)]
struct Parent {
    branch: BranchLocator,
    indexed: bool,
}

struct Branch {
    admission: Admission,
    parent: Option<Parent>,
    retained_children: usize,
    children: Index<BranchLocator, CHILDREN>,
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
        retained_children: 0,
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
        self.admission.check_open()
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

struct Slot<Permit: 'static, Placement> {
    placement: Placement,
    generation: Option<Generation>,
    ledger: Ledger<Permit>,
    branch: Branch,
}

impl<Permit: Copy, Placement> Slot<Permit, Placement> {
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
        if references != 0 || self.branch.retained_children != 0 || !self.branch.is_settled() {
            return Err(Error::References);
        }
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    fn next_record(&self, references: usize) -> Result<Generation, Error> {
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

/// A permanent generation and branch anchor. Only the typed ledger is
/// charged to the original Pool when pooled storage is selected.
pub struct BranchStorage<Permit: 'static, Placement: 'static>(
    TurnLock<Slot<Permit, Placement>>,
    AtomicUsize,
    #[cfg(limen_cooperative)] Option<&'static Pool<'static, Pend<Permit>>>,
);

/// Supply a branch record independently of the receiver that will install it.
pub type RecordSlot<Permit> = BranchStorage<Permit, ()>;

/// Co-locate a supplied record and a direct receiving position in one Turn.
/// The record and the receiver have independent generations and lifecycles.
pub type DirectSlot<Permit> = BranchStorage<Permit, HoldingPosition>;

impl<Permit: Copy> DirectSlot<Permit> {
    pub const fn new() -> Self {
        Self::resident(HoldingPosition::EMPTY)
    }

    #[cfg(limen_cooperative)]
    pub const fn with_pool(pool: &'static Pool<'static, Pend<Permit>>) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled(HoldingPosition::EMPTY, pool)
    }
}

impl<Permit: Copy> RecordSlot<Permit> {
    pub const fn new() -> Self {
        Self::resident(())
    }

    #[cfg(limen_cooperative)]
    pub const fn with_pool(pool: &'static Pool<'static, Pend<Permit>>) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled((), pool)
    }
}

impl<Permit: Copy, Placement: Send + 'static> BranchStorage<Permit, Placement> {
    const fn resident(placement: Placement) -> Self {
        Self(
            TurnLock::new(Slot {
                placement,
                generation: None,
                ledger: Ledger::Resident(None),
                branch: Branch::OPEN,
            }),
            AtomicUsize::new(0),
            #[cfg(limen_cooperative)]
            None,
        )
    }

    #[cfg(limen_cooperative)]
    const fn pooled(placement: Placement, pool: &'static Pool<'static, Pend<Permit>>) -> Self
    where
        Permit: Send + Sync,
    {
        Self(
            TurnLock::new(Slot {
                placement,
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
    fn publish_authority(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
        parent: Option<BranchLocator>,
    ) -> Result<PendLocator, Error>
    where
        Permit: Send,
    {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        let generation = slot.next_record(self.1.load(Ordering::Acquire))?;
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
            parent: parent.map(|branch| Parent {
                branch,
                indexed: true,
            }),
            ..Branch::OPEN
        };
        Ok(PendLocator(BranchLocator {
            storage: self,
            generation,
            depth: parent.map_or(1, |parent| parent.depth + 1),
        }))
    }

    /// Reclaim the supplied record. A co-located receiver can be serving a
    /// different branch. An exhausted leaf may still need to detach its edge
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
            Ok::<_, Error>(state.branch.parent.map(|parent| parent.branch))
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
        parent: Option<BranchLocator>,
    ) -> Result<(), Error>
    where
        Permit: Send,
    {
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        state.ready_to_reclaim(generation, self.1.load(Ordering::Acquire))?;
        let original_parent = state.branch.parent;
        if original_parent.map(|parent| parent.branch) != parent {
            return Err(Error::Receiver);
        }
        let target = BranchLocator {
            storage: self,
            generation,
            depth: 1,
        };
        if let Some(parent) = original_parent {
            let branch = parent.branch.get(held)?;
            if branch.retained_children == 0 || branch.children.has(target) != parent.indexed {
                return Err(Error::Receiver);
            }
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
        if let Some(parent) = original_parent {
            let original = parent.branch.get(held).expect("checked parent");
            if parent.indexed {
                assert!(original.children.remove(target));
            }
            original.retained_children -= 1;
        }
        let state = held.access(&self.0).expect("original protected record");
        state.branch = Branch::OPEN;
        Ok(())
    }
}

impl<Permit: Copy> DirectSlot<Permit> {
    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn check_publication(&'static self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        slot.placement.next_generation()?;
        slot.next_record(self.1.load(Ordering::Acquire))?;
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error>
    where
        Permit: Send,
    {
        let receiver = PositionRef::new(self, None, 0).prepare(held)?;
        let target = self.publish_authority(held, permit, None)?;
        let holding = receiver.install(held, HeldPend(target));
        Ok((
            holding,
            BranchRevoker {
                target: target.0,
                // The trusted issuer explicitly grants self-revocation.
                authority: target.0,
            },
        ))
    }
}

impl<Permit: Copy> Default for RecordSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Permit: Copy> Default for DirectSlot<Permit> {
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
struct BranchLocator {
    storage: &'static dyn PendStorage,
    generation: Generation,
    depth: u8,
}

impl PartialEq for BranchLocator {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for BranchLocator {}

impl BranchLocator {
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
            current = branch.parent.map(|parent| parent.branch);
        }
        if current.is_some() {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

/// The target and the branch that qualifies the original revoker.
pub struct BranchRevoker {
    target: BranchLocator,
    authority: BranchLocator,
}

/// Exact locator for an admitted revocation. Recovered from the original
/// branch record, it can advance settlement without fresh revoke authority.
pub struct Sweep(BranchLocator);

impl Sweep {
    pub fn branch_id(&self) -> BranchId {
        self.0.id()
    }
}

impl BranchRevoker {
    pub fn branch_id(&self) -> BranchId {
        self.target.id()
    }

    pub fn revoke(&self) -> Result<Sweep, Error> {
        if self.target.storage.is_shut(self.target.generation)? {
            return Ok(Sweep(self.target));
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
            Ok(Sweep(self.target))
        })?
    }
}
