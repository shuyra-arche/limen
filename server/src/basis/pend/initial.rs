//! The founding kernel allocator's private spending and revocation positions.

use metal::model::{Alignment, ByteLength, PhysicalRange};

use crate::utils::{
    allocator::treaty::{
        self as allocator, AllocationConstruction, AllocationId, AllocationPermit,
        AllocationPermitSlot, Allowance, Candidate, InitialAccess, LayoutLimit, MappedStorage,
        RamPurpose,
    },
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::Error;

// A published position is never vacant again. Releasing its only holding
// cannot discard the revoker's independent observation.
struct Spend {
    permit: Option<AllocationPermit>,
    revoked: bool,
}

impl Spend {
    fn resolve(&self) -> Result<AllocationPermit, Error> {
        let permit = self.permit.ok_or(Error::Exhausted)?;
        if self.revoked {
            return Err(Error::Revoked);
        }
        Ok(permit)
    }
}

/// A permanent, preallocated private spending position for the kernel.
/// Its sole holding is never reused. It has no shared authorization root,
/// descendants or persistent uses. Admission and holding share this Turn.
pub struct InitialSpend {
    permit_slot: AllocationPermitSlot,
    record: TurnLock<Option<Spend>>,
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

    /// Bound this unissued position to its actual physical supply. The
    /// allocator checks containment on both reservation and final issue.
    pub const fn within(mut self, window: PhysicalRange) -> Self {
        self.permit_slot.window = Some(window);
        self
    }

    const fn with_permit(permit_slot: AllocationPermitSlot) -> Self {
        Self {
            permit_slot,
            record: TurnLock::new(None),
        }
    }

    /// Publish the fixed spending position and its two distinct roles in one commit.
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
            if let Some(original) = receiver {
                return Err(if original.permit.is_some() {
                    Error::Installed
                } else {
                    Error::Exhausted
                });
            }
            *receiver = Some(Spend {
                permit: Some(permit),
                revoked: false,
            });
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

/// Close authority for the exact spending position, retained after Release.
pub struct Revoker {
    position: &'static InitialSpend,
}

impl Revoker {
    pub fn revoke(&self) -> Result<(), Error> {
        self.position.record.acquire(|state| {
            state.as_mut().ok_or(Error::Receiver)?.revoked = true;
            Ok(())
        })?
    }

    pub fn revoked(&self) -> Result<bool, Error> {
        self.position
            .record
            .acquire(|state| Ok(state.as_ref().ok_or(Error::Receiver)?.revoked))?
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
            .acquire(|state| state.as_ref().ok_or(Error::Receiver)?.resolve())?
    }

    fn resolve(self, held: &mut TurnAccess<'_>) -> Result<AllocationPermit, Error> {
        held.access(&self.position.record)
            .ok_or(Error::Protection)?
            .as_ref()
            .ok_or(Error::Receiver)?
            .resolve()
    }

    /// Early rejection before private byte initialization. Publication
    /// always resolves the current authority again under its joint Turn.
    pub(crate) fn check_material(
        self,
        material: &MappedStorage<'_>,
        access: InitialAccess,
    ) -> Result<(), Error> {
        if material.initial_access(self.discover()?)? != access {
            return Err(allocator::Error::PermitLimit.into());
        }
        Ok(())
    }

    pub(crate) fn check_origin(self, allowance: &Allowance) -> Result<(), Error> {
        let permit = self.discover()?;
        if !core::ptr::eq(permit.source(), allowance.source())
            || permit.allowance() != allowance.id()
        {
            return Err(allocator::Error::PermitOrigin.into());
        }
        Ok(())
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

    /// Allocate a particular extent through the original spending position.
    /// The caller owns the construction through cancellation or delivery.
    /// No physical address is interpreted as a CPU pointer here.
    pub fn allocate(
        self,
        physical: PhysicalRange,
        alignment: Alignment,
        construction: &'static AllocationConstruction,
        observations: &mut [allocator::LookupObservation],
        mode: TurnMode,
    ) -> Result<AllocationId, Error> {
        let permit = self.discover()?;
        let request = allocator::Request::new(
            physical.length(),
            alignment,
            physical,
            None,
            permit.purpose(),
        )?;
        let mut lookup = permit.source().lookup(request, None, observations)?;
        loop {
            match lookup.step()? {
                allocator::Search::Pending => continue,
                allocator::Search::NoRange => return Err(allocator::Error::Range.into()),
                allocator::Search::Candidate(candidate) => {
                    self.reserve(candidate, construction, mode)?;
                    return self.issue(construction, mode);
                }
            }
        }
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
            // The original spending position, source and receiver are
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
            // issuing. A different spender over the same share cannot substitute.
            Ok(unsafe { permit.source().issue(held, receiver, permit) }?)
        })?
    }

    /// End the one external holding. Existing Allocator obligations remain
    /// in their original construction and source records.
    pub fn release(self) -> Result<(), Error> {
        self.position.record.acquire(|state| {
            let original = state.as_mut().ok_or(Error::Receiver)?;
            original.permit.take().ok_or(Error::Exhausted)?;
            Ok(())
        })?
    }
}
