//! One preclaimed, independently recoverable DMA operation per binding.
use super::{
    Error, Material, NestWorker, RequesterAssociation, RequesterSlot, TurnMode, TurnWorkspace, pend,
};
use crate::basis::cell::Rights;
use limen_treaty::model::ByteLength;

use crate::metal::memory::access::treaty::dma::{DmaDirection, RequesterDma};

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
    /// satisfies the RequesterDma contract over all of its transaction paths.
    pub unsafe fn attach_dma(
        &self,
        driver: &'static mut dyn RequesterDma,
    ) -> Result<(), (&'static mut dyn RequesterDma, Error)> {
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

    pub fn detach_dma(&self) -> Result<&'static mut dyn RequesterDma, Error> {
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
        direction: DmaDirection,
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
        direction: DmaDirection,
        members: RequesterMembers,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if members == RequesterMembers::Both && direction == DmaDirection::WriteMemory {
            return Err(Error::Scope);
        }
        if original.context.nest() != self.id() || bytes.get() == 0 {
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
        let binding = self.binding;
        let admission = binding.projection_admission(projection)?;
        let grant = binding.state().acquire(|state| {
            state
                .context_record(original.context)?
                .requester
                .and_then(|member| member.grant)
                .ok_or(Error::Scope)
        })??;
        let mut space = TurnWorkspace::<{ 2 + 3 * pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        admission.plan(&mut plan)?;
        grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            grant.check_admission(held).map_err(Error::Pend)?;
            if !admission.device_active(binding, held, source.id(), run.reservation)? {
                return Err(Error::Shut);
            }
            let state = held.access(binding.state()).expect("original Nest");
            let member = state
                .context_record(original.context)?
                .requester
                .ok_or(Error::Gone)?;
            if member.source != source.id() || member.grant != Some(grant) || member.revoking {
                return Err(Error::Shut);
            }
            let position = state
                .context_record(original.context)?
                .material
                .ok_or(Error::Scope)?
                .index();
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
                        | (DmaDirection::ReadMemory, Rights::READ)
                        | (DmaDirection::WriteMemory, Rights::WRITE)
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
            // First potentially visible hardware write already has a unique
            // worker, original data access and unconditional retirement path.
            run.withdrawing = true;
            if members != RequesterMembers::Peer {
                run.dma_pending = true;
                unsafe { resident.control.function.enable() }.map_err(|_| Error::State)?;
                if !unsafe { driver.submit(start, bytes, direction) } {
                    return Err(Error::State);
                }
            }
            if members != RequesterMembers::Primary {
                unsafe {
                    resident
                        .peer
                        .as_mut()
                        .expect("validated pair")
                        .submit(start, bytes, direction)
                }?;
            }
            Ok(())
        })?
    }
}
