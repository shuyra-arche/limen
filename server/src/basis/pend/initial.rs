//! The founding kernel allocator's fixed spending and revocation positions.

use limen_treaty::model::{Alignment, ByteLength};

use crate::metal::{
    identity::treaty::Generation,
    memory::allocator::treaty::{
        self as allocator, AllocationConstruction, AllocationId, AllocationPermit,
        AllocationPermitSlot, Allowance, Candidate, InitialAccess, LayoutLimit, MappedStorage,
        RamPurpose,
    },
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{Error, LeafSlot};

/// A permanent, preallocated position for the kernel's initial spending Pend.
/// Its sole holding position is never reused. The initial branch has no parent,
/// descendants or persistent uses. Its gate and holding share this Turn.
pub struct InitialSpend {
    permit_slot: AllocationPermitSlot,
    record: TurnLock<LeafSlot<AllocationPermit>>,
}

/// Preallocated receiving fields of the actual spending and close owners.
pub struct Initial<'receiver> {
    pub spending: &'receiver mut Option<Handle>,
    pub closing: &'receiver mut Option<Revoker>,
}

impl InitialSpend {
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
        Self::with_permit(AllocationPermitSlot::cells(InitialAccess::ReadWrite))
    }

    /// Supply a distinct initial spending position whose original ordinary
    /// Cell holding can read and execute the initialized image.
    pub const fn for_executable_cells() -> Self {
        Self::with_permit(AllocationPermitSlot::cells(InitialAccess::ReadExecute))
    }

    const fn with_permit(permit_slot: AllocationPermitSlot) -> Self {
        Self {
            permit_slot,
            record: TurnLock::new(LeafSlot::EMPTY),
        }
    }

    /// Install the first root and its two distinct roles in one commit.
    ///
    /// # Safety
    ///
    /// The trusted boot owner must still have initial issuance authority
    /// for this Allowance and the exact kernel receiver. The InitialSpend is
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
        plan.insert(&self.record).expect("initial InitialSpend");
        allowance.plan_initial_permit(&mut plan)?;
        plan.acquire(mode, |held| {
            let permit = allowance.issue_initial_permit(held, &self.permit_slot, limit)?;
            let receiver = held.access(&self.record).expect("initial InitialSpend");
            if let Some(root) = &receiver.record {
                return Err(if root.is_held() {
                    Error::Installed
                } else {
                    Error::Exhausted
                });
            }
            receiver.publish(Generation::FIRST, permit);
            *roles.spending = Some(Handle { position: self });
            *roles.closing = Some(Revoker { position: self });
            Ok(())
        })?
    }
}

impl Default for InitialSpend {
    fn default() -> Self {
        Self::new()
    }
}

/// Close authority for this exact root, independently retained after Release.
pub struct Revoker {
    position: &'static InitialSpend,
}

impl Revoker {
    pub fn revoke(&self) -> Result<(), Error> {
        self.position.record.acquire(|root| {
            root.get_mut(Generation::FIRST)?.shut();
            Ok(())
        })?
    }

    pub fn revoked(&self) -> Result<bool, Error> {
        self.position
            .record
            .acquire(|root| Ok(root.get(Generation::FIRST)?.is_shut()))?
    }
}

/// An observation of the exact permanent initial spending position. Copying
/// it does not establish another holding.
#[derive(Clone, Copy)]
pub struct Handle {
    position: &'static InitialSpend,
}

impl Handle {
    fn discover(self) -> Result<AllocationPermit, Error> {
        self.position
            .record
            .acquire(|root| root.get(Generation::FIRST)?.resolve())?
    }

    fn resolve(self, held: &mut TurnAccess<'_>) -> Result<AllocationPermit, Error> {
        held.access(&self.position.record)
            .ok_or(Error::Protection)?
            .get(Generation::FIRST)?
            .resolve()
    }

    pub(crate) fn plan_initial_access(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        let permit = self.discover()?;
        plan.insert(&self.position.record)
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
        plan.insert(&self.position.record)
            .expect("original InitialSpend");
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
        plan.insert(&self.position.record)
            .expect("original InitialSpend");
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
        self.position.record.acquire(|root| {
            root.get_mut(Generation::FIRST)?.consume()?;
            Ok(())
        })?
    }
}
