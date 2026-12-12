//! An Allocator-issued limit carried by the current spending holding.

use core::ptr;
use metal::model::{Alignment, ByteLength, PhysicalRange};

use crate::utils::sync::treaty::{TurnAccess, TurnPlan};

use super::super::{Allocator, Allowance, AllowanceId, Candidate, Error, RamPurpose};

/// Access ceiling recorded by the original issuer for first publication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InitialAccess {
    ReadWrite,
    ReadExecute,
}

/// Immutable purpose of one permanently supplied initial Pend receiver.
/// Pend controls whether its single holding is installed or can still spend.
pub(crate) struct AllocationPermitSlot {
    purpose: RamPurpose,
    pub(crate) window: Option<PhysicalRange>,
    initial: Option<InitialAccess>,
}

impl AllocationPermitSlot {
    pub(crate) const fn metadata() -> Self {
        Self {
            window: None,
            purpose: RamPurpose::Metadata,
            initial: None,
        }
    }

    pub(crate) const fn page_tables() -> Self {
        Self {
            window: None,
            purpose: RamPurpose::PageTable,
            initial: Some(InitialAccess::ReadWrite),
        }
    }

    pub(crate) const fn cells(initial: InitialAccess) -> Self {
        Self {
            window: None,
            purpose: RamPurpose::Cell,
            initial: Some(initial),
        }
    }

    pub(in crate::utils::allocator) fn initial_access(&self) -> Option<InitialAccess> {
        self.initial
    }

    pub(in crate::utils::allocator) fn matches(&self, other: &Self) -> bool {
        ptr::eq(self, other)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct LayoutLimit {
    maximum: ByteLength,
    alignment: Alignment,
}

impl LayoutLimit {
    pub(crate) fn new(maximum: ByteLength, alignment: Alignment) -> Result<Self, Error> {
        if maximum.get() == 0 {
            return Err(Error::PermitLimit);
        }
        Ok(Self { maximum, alignment })
    }
}

/// The exact share and policy of an initial spending holding. A copy of this
/// value identifies the holding and its limits but does not establish liveness.
#[derive(Clone, Copy)]
pub(crate) struct AllocationPermit {
    source: &'static Allocator,
    allowance: AllowanceId,
    slot: &'static AllocationPermitSlot,
    limit: LayoutLimit,
}

impl AllocationPermit {
    pub(crate) fn source(self) -> &'static Allocator {
        self.source
    }

    pub(crate) fn allowance(self) -> AllowanceId {
        self.allowance
    }

    pub(crate) fn purpose(self) -> RamPurpose {
        self.slot.purpose
    }

    pub(crate) fn plan_allowance(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(self.source.slot(self.allowance)?)
            .map_err(|_| Error::Capacity)
    }

    pub(crate) fn check_allowance(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        held.access(self.source.slot(self.allowance)?)
            .ok_or(Error::Protection)?
            .open(self.allowance)?;
        Ok(())
    }

    pub(in crate::utils::allocator) fn slot(self) -> &'static AllocationPermitSlot {
        self.slot
    }

    pub(in crate::utils::allocator) fn check(
        self,
        source: &Allocator,
        candidate: Candidate,
    ) -> Result<(), Error> {
        if !ptr::eq(source, self.source) {
            return Err(Error::PermitOrigin);
        }
        let request = candidate.request();
        let description = source.region(candidate.region())?.description();
        let physical = candidate.physical();
        if !request.accepts(description)
            || !description.physical.covers(physical)
            || !request
                .buddy
                .window()
                .is_some_and(|window| window.covers(physical))
            || physical.length() != request.length()
            || !physical.start().is_aligned(request.alignment())
            || self
                .slot
                .window
                .is_some_and(|window| !window.covers(physical))
            || request.purpose() != self.slot.purpose
            || request.length() > self.limit.maximum
            || request.alignment() > self.limit.alignment
        {
            return Err(Error::PermitLimit);
        }
        Ok(())
    }
}

impl Allowance {
    pub(crate) fn plan_initial_permit<'a>(&self, plan: &mut TurnPlan<'a, '_>) -> Result<(), Error> {
        plan.insert(self.source().slot(self.id())?)
            .map_err(|_| Error::Capacity)
    }

    /// Issue a source-local policy for a permanent receiver whose installation
    /// the trusted boot and Pend owners are jointly committing.
    pub(crate) fn issue_initial_permit(
        &self,
        held: &mut TurnAccess<'_>,
        slot: &'static AllocationPermitSlot,
        limit: LayoutLimit,
    ) -> Result<AllocationPermit, Error> {
        held.access(self.source().slot(self.id())?)
            .ok_or(Error::Protection)?
            .open(self.id())?;
        Ok(AllocationPermit {
            source: self.source(),
            allowance: self.id(),
            slot,
            limit,
        })
    }
}

/// A bounded ordinary spending position. Its original Allowance owns the
/// balance and shut decision. No region or allocation is reserved by issuance.
pub struct CellBudget {
    allowance: &'static Allowance,
    slot: AllocationPermitSlot,
    window: PhysicalRange,
    limit: LayoutLimit,
}

impl CellBudget {
    /// # Safety
    /// The original allowance owner authorizes this exclusive RAM window
    /// for ordinary writable Cells until the share is shut.
    pub unsafe fn new(
        allowance: &'static Allowance,
        window: PhysicalRange,
        alignment: Alignment,
    ) -> Result<Self, Error> {
        let mut slot = AllocationPermitSlot::cells(InitialAccess::ReadWrite);
        slot.window = Some(window);
        Ok(Self {
            allowance,
            slot,
            window,
            limit: LayoutLimit::new(window.length(), alignment)?,
        })
    }
    pub(crate) fn permit(&'static self) -> AllocationPermit {
        AllocationPermit {
            source: self.allowance.source(),
            allowance: self.allowance.id(),
            slot: &self.slot,
            limit: self.limit,
        }
    }
    pub(crate) fn allocate(
        &'static self,
        receiver: &'static super::super::AllocationConstruction,
        observations: &mut [super::super::treaty::LookupObservation],
    ) -> Result<super::super::AllocationId, Error> {
        use super::super::treaty::{Request, Search};
        use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
        let permit = self.permit();
        let source = permit.source();
        let request = Request::new(
            self.window.length(),
            self.limit.alignment,
            self.window,
            None,
            RamPurpose::Cell,
        )?;
        let mut lookup = source.lookup(request, None, observations)?;
        let candidate = loop {
            match lookup.step()? {
                Search::Pending => continue,
                Search::NoRange => return Err(Error::Range),
                Search::Candidate(candidate) => break candidate,
            }
        };
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        source.plan_construction(&mut plan, candidate.region(), permit.allowance(), receiver)?;
        plan.acquire(TurnMode::Fast, |held| {
            // Original balance, receiver and candidate region remain locked
            // through both transitions. Shut cannot split reserve from issue.
            unsafe { source.reserve(held, candidate, permit, receiver) }?;
            unsafe { source.issue(held, receiver, permit) }
        })?
    }
}
