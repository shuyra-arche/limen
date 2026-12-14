//! One preclaimed, independently recoverable DMA operation per binding.
use super::link::Activity;
use super::{Custody, RequesterAssociation, RequesterSlot};
use crate::basis::cell::Rights;
use crate::basis::{
    nest::{Error, Phase},
    pend,
};
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
use metal::model::ByteLength;

use metal::memory::access::treaty::command::{CommandControl, Direction};

/// Select the original issuing functions of a fixed group. Both members can
/// read the same authorized range concurrently. A writer must be exclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequesterMembers {
    Primary,
    Peer,
    Both,
}

impl RequesterSlot {
    /// # Safety
    /// The supplied device control belongs to this exact stopped group and
    /// satisfies the CommandControl contract over all of its transaction paths.
    pub unsafe fn attach_command(
        &self,
        driver: &'static mut dyn CommandControl,
    ) -> Result<(), (&'static mut dyn CommandControl, Error)> {
        let Ok(mut slot) = self.0.try_borrow_mut() else {
            return Err((driver, Error::Busy));
        };
        let Some(source) = slot.as_mut() else {
            return Err((driver, Error::Gone));
        };
        if source.position.association().is_some() || source.command.is_some() {
            return Err((driver, Error::Busy));
        }
        source.command = Some(driver);
        Ok(())
    }

    pub fn detach_command(&self) -> Result<&'static mut dyn CommandControl, Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let source = slot.as_mut().ok_or(Error::Gone)?;
        if source.position.association().is_some() {
            return Err(Error::Busy);
        }
        source.command.take().ok_or(Error::Gone)
    }
}

impl Custody {
    /// Claim one transfer starting at the original projected address. The
    /// resident worker drives drain and withdrawal even if the submitter
    /// leaves. A partial hardware submission returns State and remains
    /// discoverable in the original link; never repeat the command.
    ///
    /// # Safety
    /// Synchronize outside CPU accesses to this physical buffer. Meet the
    /// attaching platform's stable, coherent, exclusive device contract.
    pub unsafe fn submit_command(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        bytes: ByteLength,
        direction: Direction,
        mode: TurnMode,
    ) -> Result<(), Error> {
        unsafe {
            self.submit_group_command(
                original,
                source,
                bytes,
                direction,
                RequesterMembers::Primary,
                mode,
            )
        }
    }

    /// Claim one command per physical member of a prequalified pair, addressing
    /// the same original grant. Both source controls remain recoverable after
    /// partial submission or an unconfirmed acknowledgement.
    ///
    /// # Safety
    /// Meet the source and buffer synchronization contract of `submit_command`
    /// for both original functions. Serialize external access to the projected range.
    pub unsafe fn submit_group_command(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        bytes: ByteLength,
        direction: Direction,
        members: RequesterMembers,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if members == RequesterMembers::Both && direction == Direction::WriteMemory {
            return Err(Error::Scope);
        }
        if original.context().nest() != self.id() || bytes.get() == 0 {
            return Err(Error::Scope);
        }
        let mut slot = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let resident = slot.as_mut().ok_or(Error::Gone)?;
        let run = resident
            .position
            .association_mut()
            .filter(|a| a.original == original)
            .ok_or(Error::Gone)?;
        let projection = run.projection.ok_or(Error::Scope)?;
        if run.activity != Activity::Open {
            return Err(Error::Shut);
        }
        let driver = resident.command.as_mut().ok_or(Error::Scope)?;
        let binding = self.locator();
        let admission = binding.view_admission(projection)?;
        let grant = binding.state().acquire(|state| {
            let grant = state
                .association(original.id())?
                .grant
                .ok_or(Error::Scope)?;
            self.check(state)?;
            Ok::<_, Error>(grant)
        })??;
        // The exclusive worker and source keep this native material, range,
        // drivers and function selection stable across the joint claim.
        if original.context() != self.context() {
            return Err(Error::Scope);
        }
        let material = &self.payload;
        let work = material.effects.only().retained(projection)?;
        if !material
            .native
            .binding_active(original.binding)
            .ok_or(Error::State)?
        {
            return Err(Error::Busy);
        }
        let start = work.range.start();
        if bytes.get() > work.range.length().get()
            || !matches!(
                (direction, work.rights),
                (_, Rights::READ_WRITE)
                    | (Direction::ReadMemory, Rights::READ)
                    | (Direction::WriteMemory, Rights::WRITE)
            )
            || (members != RequesterMembers::Peer
                && !driver.supports(start.get(), bytes.get(), direction))
        {
            return Err(Error::Scope);
        }
        if members != RequesterMembers::Primary {
            let peer = resident.peer.as_mut().ok_or(Error::Scope)?;
            if !peer.ready() || !peer.supports(start, bytes, direction) {
                return Err(Error::Scope);
            }
            if !peer.stopped()? {
                return Err(Error::Busy);
            }
        }
        // Both directory selections must have finished before enabling even one member.
        if resident.peer.as_ref().is_some_and(|peer| !peer.ready()) {
            return Err(Error::Busy);
        }
        if resident
            .control
            .function
            .enabled()
            .map_err(|_| Error::State)?
        {
            return Err(Error::Busy);
        }
        let mut space = TurnWorkspace::<{ 3 + 4 * pend::CHAIN_TURNS }>::new();
        let mut pins = [const { None }; 4 * pend::HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        source.qualification().plan(&mut plan)?;
        admission.plan(&mut plan)?;
        grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            source.qualification().check_open(held)?;
            grant.check_admission(held).map_err(Error::Pend)?;
            if !admission.refresh_for_source(
                binding,
                held,
                source.qualification(),
                source.id(),
                Some(original.id()),
            )? {
                return Err(Error::Shut);
            }
            let state = held.access(binding.state()).expect("original Nest");
            let member = state.association(original.id())?;
            if member.grant != Some(grant)
                || member.stage == crate::basis::nest::deck::link::Stage::Closing
            {
                return Err(Error::Shut);
            }
            self.check(state)?;
            if state.record(binding.id())?.phase != Phase::Living {
                return Err(Error::Shut);
            }
            // One association can claim exactly once. Each selected original
            // source has a prepaid drain position before the first PCI write.
            run.activity = match members {
                RequesterMembers::Primary | RequesterMembers::Both => Activity::DrainingPrimary,
                RequesterMembers::Peer => Activity::Closing,
            };
            if members != RequesterMembers::Primary {
                resident.peer.as_mut().expect("validated pair").claim();
            }
            Ok::<_, Error>(())
        })??;

        if run.primary_pending()
            && (unsafe { resident.control.function.enable() }.is_err()
                || !unsafe { driver.submit(start.get(), bytes.get(), direction) })
        {
            // Primary may have issued. The peer has not reached its enable.
            if members == RequesterMembers::Both {
                unsafe {
                    resident
                        .peer
                        .as_mut()
                        .expect("validated pair")
                        .cancel_unissued()
                };
            }
            return Err(Error::State);
        }
        if members != RequesterMembers::Primary {
            unsafe {
                resident
                    .peer
                    .as_mut()
                    .expect("validated pair")
                    .issue_claimed(start, bytes, direction)
            }?;
        }
        Ok(())
    }
}
