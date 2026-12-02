//! One preclaimed, independently recoverable DMA operation per binding.
use super::{
    Error, Material, NestWorker, RequesterAssociation, RequesterSlot, TurnMode, TurnWorkspace, pend,
};
use crate::basis::cell::Rights;
use limen_treaty::model::ByteLength;

use crate::metal::memory::access::treaty::command::{CommandControl, Direction};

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
    pub unsafe fn attach_dma(
        &self,
        driver: &'static mut dyn CommandControl,
    ) -> Result<(), (&'static mut dyn CommandControl, Error)> {
        let Ok(mut slot) = self.0.try_borrow_mut() else {
            return Err((driver, Error::Busy));
        };
        let Some(source) = slot.as_mut() else {
            return Err((driver, Error::Gone));
        };
        if source.position.association().is_some() || source.dma.is_some() {
            return Err((driver, Error::Busy));
        }
        source.dma = Some(driver);
        Ok(())
    }

    pub fn detach_dma(&self) -> Result<&'static mut dyn CommandControl, Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let source = slot.as_mut().ok_or(Error::Gone)?;
        if source.position.association().is_some() {
            return Err(Error::Busy);
        }
        source.dma.take().ok_or(Error::Gone)
    }
}

impl<W> NestWorker<'_, '_, W> {
    /// Claim one transfer starting at the original projected address. The
    /// resident worker drives drain and withdrawal even if the submitter
    /// leaves. A partial hardware submission returns State and remains
    /// discoverable in the original association; never repeat the command.
    ///
    /// # Safety
    /// Synchronize outside CPU accesses to this physical buffer. Meet the
    /// attaching platform's stable, coherent, exclusive device contract.
    pub unsafe fn submit_requester_dma(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        bytes: ByteLength,
        direction: Direction,
        mode: TurnMode,
    ) -> Result<(), Error> {
        unsafe {
            self.submit_requester_group_dma(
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
    /// Meet the source and buffer synchronization contract of `submit_requester_dma`
    /// for both original functions. Serialize external access to the projected range.
    pub unsafe fn submit_requester_group_dma(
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
        if run.withdrawing || run.dma_pending {
            return Err(Error::Shut);
        }
        let driver = resident.dma.as_mut().ok_or(Error::Scope)?;
        let binding = self.locator;
        let admission = binding.projection_admission(projection)?;
        let (grant, position) = binding.state().acquire(|state| {
            let record = state.context_record(original.context())?;
            Ok::<_, Error>((
                record
                    .requester
                    .filter(|member| member.id == original.id())
                    .and_then(|member| member.grant)
                    .ok_or(Error::Scope)?,
                record.material().ok_or(Error::Scope)?.index(),
            ))
        })??;
        // The exclusive worker and source keep this native material, range,
        // drivers and function selection stable across the joint claim.
        let material = self
            .context_material
            .as_ref()
            .and_then(|slots| slots.get(position))
            .and_then(Option::as_ref);
        let Some(Material::Device(custody, Some(work))) = material else {
            return Err(Error::State);
        };
        let usage = custody.bound().ok_or(Error::State)?;
        if usage.binding() != original.binding || !usage.active() {
            return Err(Error::Busy);
        }
        let start = work.range.start();
        if work.id != projection
            || bytes.get() > work.range.length().get()
            || !matches!(
                (direction, work.rights),
                (_, Rights::READ_WRITE)
                    | (Direction::ReadMemory, Rights::READ)
                    | (Direction::WriteMemory, Rights::WRITE)
            )
            || (members != RequesterMembers::Peer && !driver.supports(start, bytes, direction))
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
        let mut space = TurnWorkspace::<{ 3 + 3 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.qualification().plan(&mut plan)?;
        admission.plan(&mut plan)?;
        grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            source.qualification().check_open(held)?;
            grant.check_admission(held).map_err(Error::Pend)?;
            if !admission.device_active(binding, held, source.id(), Some(original.id()))? {
                return Err(Error::Shut);
            }
            let state = held.access(binding.state()).expect("original Nest");
            let member = state
                .context_record(original.context())?
                .requester
                .ok_or(Error::Gone)?;
            if member.id != original.id() || member.grant != Some(grant) || member.revoking {
                return Err(Error::Shut);
            }
            let current_position = state
                .context_record(original.context())?
                .material()
                .ok_or(Error::Scope)?
                .index();
            if position != current_position
                || state.record(binding.id())?.phase != super::Phase::Open
            {
                return Err(Error::Shut);
            }
            // One association can claim exactly once. Each selected original
            // source has a prepaid drain position before the first PCI write.
            run.withdrawing = true;
            run.dma_pending = members != RequesterMembers::Peer;
            if members != RequesterMembers::Primary {
                resident.peer.as_mut().expect("validated pair").pending = true;
            }
            Ok::<_, Error>(())
        })??;

        if run.dma_pending
            && (unsafe { resident.control.function.enable() }.is_err()
                || !unsafe { driver.submit(start, bytes, direction) })
        {
            // Primary may have issued. The peer has not reached its enable.
            if members == RequesterMembers::Both {
                resident.peer.as_mut().expect("validated pair").pending = false;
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
