//! Held authorization and trusted kernel root installation.

use core::ptr;
use limen_treaty::model::{Alignment, ByteLength};

#[cfg(any(limen_cooperative, test))]
pub mod first_issue;

use crate::metal::{
    identity::treaty::Generation,
    memory::allocator::treaty::{
        self as allocator, AllocationConstruction, AllocationId, AllocationPermit,
        AllocationPermitSlot, Allowance, Candidate, InitialAccess, LayoutLimit, MappedStorage,
        RamPurpose,
    },
    sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Receiver,
    Installed,
    Revoked,
    Exhausted,
    Protection,
    Source(allocator::Error),
    Acquire(TurnAcquireError),
}

impl From<allocator::Error> for Error {
    fn from(error: allocator::Error) -> Self {
        Self::Source(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

enum Admission {
    Open,
    Shut,
}

enum HoldingState {
    Held,
    Exhausted,
}

struct Branch {
    admission: Admission,
}

struct Pend<Permit> {
    permit: Permit,
    holding: HoldingState,
}

/// The co-located Pend and Branch for the resident single-holding paths.
/// The original resource owner serializes changes to both in its Turn.
pub(crate) struct Root<Permit> {
    pend: Pend<Permit>,
    branch: Branch,
}

impl<Permit: Copy> Root<Permit> {
    pub(crate) fn held(permit: Permit) -> Self {
        Self {
            pend: Pend {
                permit,
                holding: HoldingState::Held,
            },
            branch: Branch {
                admission: Admission::Open,
            },
        }
    }

    fn is_held(&self) -> bool {
        matches!(self.pend.holding, HoldingState::Held)
    }

    pub(crate) fn resolve(&self) -> Result<Permit, Error> {
        if !self.is_held() {
            return Err(Error::Exhausted);
        }
        match self.branch.admission {
            Admission::Open => Ok(self.pend.permit),
            Admission::Shut => Err(Error::Revoked),
        }
    }

    pub(crate) fn consume(&mut self) -> Result<Permit, Error> {
        if !self.is_held() {
            return Err(Error::Exhausted);
        }
        self.pend.holding = HoldingState::Exhausted;
        Ok(self.pend.permit)
    }

    pub(crate) fn shut(&mut self) {
        self.branch.admission = Admission::Shut;
    }
}

/// The authorization record supplied by a resident root owner. Its generation
/// advances on publication, independently of consent and receipt generations.
/// The owner keeps the backing storage and protects it with its existing Turn.
struct ResidentRoot<Permit> {
    generation: Option<Generation>,
    record: Option<Root<Permit>>,
}

impl<Permit> ResidentRoot<Permit> {
    const EMPTY: Self = Self {
        generation: None,
        record: None,
    };

    fn get(&self, generation: Generation) -> Result<&Root<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.record.as_ref().ok_or(Error::Receiver)
    }

    fn get_mut(&mut self, generation: Generation) -> Result<&mut Root<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.record.as_mut().ok_or(Error::Receiver)
    }
}

impl<Permit: Copy> ResidentRoot<Permit> {
    fn next_publication(&self) -> Result<Generation, Error> {
        if self.record.as_ref().is_some_and(Root::is_held) {
            return Err(Error::Installed);
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }

    fn publish(&mut self, generation: Generation, permit: Permit) {
        assert_eq!(self.next_publication(), Ok(generation));
        self.generation = Some(generation);
        self.record = Some(Root::held(permit));
    }

    #[cfg(any(limen_cooperative, test))]
    fn reclaim(&mut self, generation: Generation) -> Result<(), Error> {
        if self.get(generation)?.is_held() {
            return Err(Error::Receiver);
        }
        self.record = None;
        Ok(())
    }
}

/// A resident, prepaid receive position for a domain-issued kernel root.
/// Distinct roots are independent, with no derivation in this kernel path.
pub struct RootSlot<Permit>(TurnLock<ResidentRoot<Permit>>);

impl<Permit: Copy + 'static> RootSlot<Permit> {
    pub const fn new() -> Self {
        Self(TurnLock::new(ResidentRoot::EMPTY))
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.0)
            .expect("original root receive position");
    }

    /// Check the actual receiving position before the owning domain commits.
    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn check_publication(&'static self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let root = held.access(&self.0).ok_or(Error::Protection)?;
        root.next_publication().map(|_| ())
    }

    /// The domain owner admits the permit and the recipient in this Turn.
    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(RootHolding<Permit>, RootRevoker<Permit>), Error> {
        let root = held.access(&self.0).ok_or(Error::Protection)?;
        let generation = root.next_publication()?;
        root.publish(generation, permit);
        let reference = RootRef {
            slot: self,
            generation,
        };
        Ok((RootHolding(reference), RootRevoker(reference)))
    }
}

impl<Permit: Copy + 'static> Default for RootSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

/// Reference to the original root for coordination and liveness checks.
/// It carries no holding or revocation authority.
pub struct RootRef<Permit: 'static> {
    slot: &'static RootSlot<Permit>,
    generation: Generation,
}

impl<Permit> Clone for RootRef<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for RootRef<Permit> {}

impl<Permit> PartialEq for RootRef<Permit> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.slot, other.slot) && self.generation == other.generation
    }
}

impl<Permit> Eq for RootRef<Permit> {}

impl<Permit: Copy> RootRef<Permit> {
    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        let root = held.access(&self.slot.0).ok_or(Error::Protection)?;
        root.get(self.generation)?.resolve()
    }
}

/// The exact original holding. Copies refer to the same independently
/// revocable root and all lose operation authority when the holder releases.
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

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.plan(plan);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.0.resolve(held)
    }

    /// End the held root together with the owning domain's accepted effect.
    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let root = held.access(&self.0.slot.0).ok_or(Error::Protection)?;
        root.get_mut(self.0.generation)?.consume()?;
        Ok(())
    }

    pub fn release(self) -> Result<(), Error> {
        self.0.slot.0.acquire(|root| {
            root.get_mut(self.0.generation)?.consume()?;
            Ok(())
        })?
    }
}

/// Authority to close one original root independently of the actual holder.
pub struct RootRevoker<Permit: 'static>(RootRef<Permit>);

impl<Permit: Copy> RootRevoker<Permit> {
    pub fn revoke(&self) -> Result<(), Error> {
        self.0.slot.0.acquire(|root| {
            root.get_mut(self.0.generation)?.shut();
            Ok(())
        })?
    }
}

/// The permanent kernel space's preallocated initial receive position. The
/// sole local handle is never reused. The initial branch has no parent,
/// descendants or persistent uses. Its gate and holding share this Turn.
pub struct PendSpace {
    permit_slot: AllocationPermitSlot,
    root: TurnLock<ResidentRoot<AllocationPermit>>,
}

/// Preallocated receiving fields of the actual spending and close owners.
pub struct Initial<'receiver> {
    pub spending: &'receiver mut Option<Handle>,
    pub closing: &'receiver mut Option<Revoker>,
}

impl PendSpace {
    pub const fn new() -> Self {
        Self::with_permit(AllocationPermitSlot::metadata())
    }

    /// Supply the permanent initial spending position for table pages.
    /// The trusted boot issuer supplies the actual source and layout bounds.
    pub const fn for_page_tables() -> Self {
        Self::with_permit(AllocationPermitSlot::page_tables())
    }

    /// Supply the permanent initial spending position for ordinary RAM Cells.
    /// The original issuer bounds the first publication to Read/Write; this
    /// spending position does not itself grant access to a published Cell.
    pub const fn for_cells() -> Self {
        Self::with_permit(AllocationPermitSlot::cells())
    }

    const fn with_permit(permit_slot: AllocationPermitSlot) -> Self {
        Self {
            permit_slot,
            root: TurnLock::new(ResidentRoot::EMPTY),
        }
    }

    /// Install the first root and its two distinct roles in one commit.
    ///
    /// # Safety
    ///
    /// The trusted boot owner must still have initial issuance authority
    /// for this Allowance and the exact kernel receiver. The PendSpace is
    /// already in permanent, supplied storage and is the original receiver.
    /// Both output fields must be the durable receivers of their own roles.
    pub unsafe fn publish_initial(
        &'static self,
        allowance: &Allowance,
        maximum: ByteLength,
        alignment: Alignment,
        roles: Initial<'_>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let limit = LayoutLimit::new(maximum, alignment)?;
        if roles.spending.is_some() || roles.closing.is_some() {
            return Err(Error::Receiver);
        }
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        plan.insert(&self.root).expect("initial PendSpace");
        allowance.plan_initial_permit(&mut plan)?;
        plan.acquire(mode, |held| {
            let permit = allowance.issue_initial_permit(held, &self.permit_slot, limit)?;
            let receiver = held.access(&self.root).expect("initial PendSpace");
            if let Some(root) = &receiver.record {
                return Err(if root.is_held() {
                    Error::Installed
                } else {
                    Error::Exhausted
                });
            }
            receiver.publish(Generation::FIRST, permit);
            *roles.spending = Some(Handle { space: self });
            *roles.closing = Some(Revoker { space: self });
            Ok(())
        })?
    }
}

impl Default for PendSpace {
    fn default() -> Self {
        Self::new()
    }
}

/// Close authority for this exact root, independently retained after Release.
pub struct Revoker {
    space: &'static PendSpace,
}

impl Revoker {
    pub fn revoke(&self) -> Result<(), Error> {
        self.space.root.acquire(|root| {
            root.get_mut(Generation::FIRST)?.shut();
            Ok(())
        })?
    }

    pub fn revoked(&self) -> Result<bool, Error> {
        self.space.root.acquire(|root| {
            Ok(matches!(
                root.get(Generation::FIRST)?.branch.admission,
                Admission::Shut
            ))
        })?
    }
}

/// A local address in one exact, permanent PendSpace. Copies can refer only
/// to the same holding. They do not establish additional external holdings.
#[derive(Clone, Copy)]
pub struct Handle {
    space: &'static PendSpace,
}

impl Handle {
    fn discover(self) -> Result<AllocationPermit, Error> {
        self.space
            .root
            .acquire(|root| root.get(Generation::FIRST)?.resolve())?
    }

    fn resolve(self, held: &mut TurnAccess<'_>) -> Result<AllocationPermit, Error> {
        held.access(&self.space.root)
            .ok_or(Error::Protection)?
            .get(Generation::FIRST)?
            .resolve()
    }

    pub(crate) fn plan_initial_access(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let permit = self.discover()?;
        plan.insert(&self.space.root)
            .expect("original spending position");
        permit.plan_allowance(plan)?;
        Ok(())
    }

    pub(crate) fn initial_access(
        self,
        held: &mut TurnAccess<'_>,
        storage: &MappedStorage<'_>,
        purpose: RamPurpose,
    ) -> Result<InitialAccess, Error> {
        let permit = self.resolve(held)?;
        let initial = storage.initial_access(permit)?;
        if permit.purpose() != purpose {
            return Err(allocator::Error::PermitLimit.into());
        }
        permit.check_allowance(held)?;
        Ok(initial)
    }

    pub fn reserve(
        self,
        candidate: Candidate,
        receiver: &'static AllocationConstruction,
        mode: TurnMode,
    ) -> Result<AllocationId, Error> {
        let permit = self.discover()?;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&self.space.root).expect("original PendSpace");
        permit.source().plan_construction(
            &mut plan,
            candidate.region(),
            permit.allowance(),
            receiver,
        )?;
        plan.acquire(mode, |held| {
            let permit = self.resolve(held)?;
            // The original holding, its root branch, source and receiver are
            // all protected by this plan. Nothing from discovery authorizes.
            Ok(unsafe { permit.source().reserve(held, candidate, permit, receiver) }?)
        })?
    }

    pub fn issue(
        self,
        receiver: &'static AllocationConstruction,
        mode: TurnMode,
    ) -> Result<AllocationId, Error> {
        let permit = self.discover()?;
        let (region, allowance) = receiver.reservation()?;
        if allowance != permit.allowance() {
            return Err(allocator::Error::PermitOrigin.into());
        }
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&self.space.root).expect("original PendSpace");
        permit
            .source()
            .plan_construction(&mut plan, region, allowance, receiver)?;
        plan.acquire(mode, |held| {
            let permit = self.resolve(held)?;
            // The allocator matches the original spending position before
            // issuing. A different Pend over the same share cannot substitute.
            Ok(unsafe { permit.source().issue(held, receiver, permit) }?)
        })?
    }

    /// End the one external holding. Existing Allocator obligations remain
    /// in their original construction and source records.
    pub fn release(self) -> Result<(), Error> {
        self.space.root.acquire(|root| {
            root.get_mut(Generation::FIRST)?.consume()?;
            Ok(())
        })?
    }
}
