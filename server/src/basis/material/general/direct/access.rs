//! An exclusive physical access paired with its original control use.
//! The consumer supplies storage and owns every effect beyond this pair.
use super::{
    Control, Error, HOLDING_PINS, HOLDING_TURNS, HoldingAccess, Permit, RegisteredUse, Rights,
    TurnMode, TurnWorkspace, grip, pend, ptr,
};
use metal::model::PhysicalRange;

/// The two original registrations. Losing the consumer cannot settle them.
#[must_use]
pub struct Access {
    access: grip::Access,
    grant: RegisteredUse,
}

impl Control {
    pub fn access_request(&'static self, rights: Rights) -> grip::Spec {
        grip::Spec::for_direct(self, rights)
    }

    /// Check the candidate path without effects and deliver both registrations
    /// into the consumer's prepaid position under their common Turn.
    ///
    /// # Safety
    /// Serialize this original consumer. Retain the slot and the checked path
    /// through settlement. Do not start any effect until acceptance succeeds.
    pub unsafe fn accept<T>(
        &'static self,
        slot: &mut Option<Access>,
        receiver: &'static grip::Palm,
        id: grip::Id,
        authority: HoldingAccess<Permit>,
        required: Rights,
        mode: TurnMode,
        check: impl FnOnce(PhysicalRange) -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.is_shut()? {
            return Err(Error::Shut);
        }
        if slot.is_some() {
            return Err(Error::Occupied);
        }
        let input = receiver.discover_access(id)?;
        let candidate = check(input.physical())?;
        let rights = input.rights();
        if !matches!(required, Rights::READ | Rights::WRITE | Rights::READ_WRITE)
            || !rights.covers(required)
            || !Rights::READ_WRITE.covers(rights)
        {
            return Err(Error::Access);
        }
        let mut ws = TurnWorkspace::<{ 3 + 2 * HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = ws.plan_with_pins(&mut pins);
        input.plan_access(&mut plan)?;
        authority.plan(&mut plan)?;
        self.plan(&mut plan);
        plan.acquire(mode, |held| {
            if !self.open_held(held) {
                return Err(Error::Shut);
            }
            if !authority.resolve(held)?.admits(self) {
                return Err(Error::Scope);
            }
            let control = authority.prepare_use(held, id.consumer::<Self>())?;
            let (access, grant) = input.accept_direct(held, self, control)?;
            *slot = Some(Access { access, grant });
            Ok::<_, Error>(())
        })??;
        Ok(candidate)
    }
}

impl Access {
    pub fn id(&self) -> grip::Id {
        self.access.id()
    }

    /// # Safety
    /// Exclude any further effects and independently prove that every
    /// previous effect has settled. On error keep the slot and retry.
    pub unsafe fn settle(original: &mut Option<Self>, mode: TurnMode) -> Result<grip::Id, Error> {
        let work = original.as_ref().ok_or(Error::Scope)?;
        let id = work.id();
        let slot = work.access.slot();
        let mut ws = TurnWorkspace::<5>::new();
        let mut pins = [const { None }; 2];
        let mut plan = ws.plan_with_pins(&mut pins);
        let grant = work.grant.locator();
        grant.plan_retirement(&mut plan)?;
        let physical = work.access.registration();
        physical.plan_retirement(&mut plan)?;
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let consumer = id.consumer::<Control>();
            if grant.retirement_target(held)? != Some(consumer)
                || physical.retirement_target(held)? != Some(consumer)
            {
                return Err(Error::Scope);
            }
            let cell = slot.locked(held);
            original
                .as_ref()
                .expect("checked physical access")
                .access
                .exclusive::<Control>(&cell)?;
            let pending = original.take().expect("checked physical access");
            pending.access.finish(held);
            pending.grant.release(held);
            Ok::<_, Error>(id)
        })?
    }

    /// Advance only the matching original. The owner still has to prove
    /// completion independently before settling either use.
    pub fn advance_revocation(
        original: &mut Option<Self>,
        sweep: &pend::Sweep,
        mode: TurnMode,
        advance: impl FnOnce(&mut Option<Self>) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        match sweep.discover(mode)? {
            pend::Discovery::Settled => Ok(true),
            pend::Discovery::Progress | pend::Discovery::Scanned => Ok(false),
            pend::Discovery::Use(edge) => {
                if original.as_ref().is_some_and(|work| {
                    work.grant.locator() == edge || work.access.registration() == edge
                }) {
                    advance(original)?;
                } else {
                    let mut space = TurnWorkspace::<1>::new();
                    let mut pins = [const { None }; 1];
                    let mut plan = space.plan_with_pins(&mut pins);
                    edge.plan_branch(&mut plan)?;
                    if plan.acquire(mode, |held| edge.check_handoff(held))?? {
                        return Err(Error::Scope);
                    }
                }
                Ok(false)
            }
        }
    }

    /// A closing Cell can hand its exact access to the resident consumer.
    pub fn accept_closed_access(
        original: Option<&Self>,
        cursor: &mut grip::Scan,
        consumer: grip::Consumer,
        id: grip::Id,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if consumer != id.consumer::<Control>() {
            return Err(Error::Scope);
        }
        let slot = cursor.slot();
        let mut ws = TurnWorkspace::<1>::new();
        let mut plan = ws.plan();
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let mut cell = slot.locked(held);
            if cursor.check_consumer(&mut cell, consumer, id)?
                && !matches!(original, Some(work) if work.access.id() == id && ptr::eq(work.access.slot(),slot)) {
                return Err(Error::Scope);
            }
            cursor.acknowledge(&mut cell, id);
            Ok(())
        })?
    }
}
