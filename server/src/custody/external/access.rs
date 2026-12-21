//! One opening per binding, with independent drain for each enabled source.
use super::{Custody, RequesterAssociation, RequesterSlot};
use crate::basis::material::Rights;
use crate::basis::{
    mapping::{Error, Phase},
    pend,
};
use crate::utils::identity::treaty::Outcome;
use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
use metal::model::ByteLength;

use metal::memory::access::treaty::Drain;

/// Select the original issuing functions of a fixed group. Both members can
/// read the same authorized range concurrently. A writer must be exclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequesterMembers {
    Primary,
    Peer,
    Both,
}

/// A single opportunity to open one of the admitted sources. An unused
/// port has no hardware effects. The original owner retains the drain even
/// if enable fails or the issuer never reports a result.
pub struct Port<'a>(Member<'a>);

enum Member<'a> {
    Primary(
        &'a mut Outcome<(), ()>,
        &'a mut metal::pci::EcamBusMaster<'static>,
        &'a mut dyn Drain,
    ),
    Peer(&'a mut metal::memory::mmu::treaty::external::peer::Peer),
}

impl<'a> Port<'a> {
    pub fn enable(self) -> Result<&'a mut dyn Drain, Error> {
        match self.0 {
            Member::Primary(pending, function, drain) => {
                *pending = Outcome::Pending(());
                unsafe { function.enable() }.map_err(|_| Error::State)?;
                Ok(drain)
            }
            Member::Peer(peer) => unsafe { Ok(peer.enable()?) },
        }
    }
}

impl RequesterSlot {
    /// # Safety
    /// The supplied device control belongs to this exact stopped group and
    /// satisfies the Drain contract over all of its transaction paths.
    pub unsafe fn attach_drain(
        &self,
        drain: &'static mut dyn Drain,
    ) -> Result<(), (&'static mut dyn Drain, Error)> {
        let Ok(mut slot) = self.0.try_borrow_mut() else {
            return Err((drain, Error::Busy));
        };
        let Some(source) = slot.as_mut() else {
            return Err((drain, Error::Gone));
        };
        if source.position.state.ready().is_some() || source.drain.is_some() {
            return Err((drain, Error::Busy));
        }
        source.drain = Some(drain);
        Ok(())
    }

    pub fn detach_drain(&self) -> Result<&'static mut dyn Drain, Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let source = slot.as_mut().ok_or(Error::Gone)?;
        if source.position.state.ready().is_some() {
            return Err(Error::Busy);
        }
        source.drain.take().ok_or(Error::Gone)
    }
}

impl Custody {
    /// Admit once against the original View and association. Both positions
    /// are reserved together. The issuer chooses which ports to exercise and
    /// in what order, outside the Turn. Only Err permits another admission
    /// attempt. No issuer result participates in retirement.
    ///
    /// # Safety
    /// Synchronize competing access. Check must be side-effect free with
    /// respect to the device. Confine each enabled member to the admitted
    /// range and rights and preserve its independent drain. Both callbacks
    /// must be bounded and cannot unwind or retain a native control.
    pub unsafe fn with_access<R>(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        bytes: ByteLength,
        required: Rights,
        members: RequesterMembers,
        mode: TurnMode,
        check: impl Fn(&dyn Drain, metal::model::ExternalRange) -> bool,
        open: impl FnOnce(Option<Port<'_>>, Option<Port<'_>>, metal::model::ExternalRange) -> R,
    ) -> Result<R, Error> {
        if !matches!(required, Rights::READ | Rights::WRITE | Rights::READ_WRITE)
            || (members == RequesterMembers::Both && required != Rights::READ)
        {
            return Err(Error::Scope);
        }
        if original.deck().nest() != self.id() || bytes.get() == 0 {
            return Err(Error::Scope);
        }
        let mut slot = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let resident = slot.as_mut().ok_or(Error::Gone)?;
        let run = source.retained(&mut resident.position, original)?;
        let view = run.view().ok_or(Error::Scope)?;
        if !run.accepting() {
            return Err(Error::Shut);
        }
        let drain = resident.drain.as_mut().ok_or(Error::Scope)?;
        let binding = self.locator();
        let admission = binding.view_admission(view)?;
        let (grant, rights) = binding.state().acquire(|state| {
            let grant = state.link(original.id())?.1.grant().ok_or(Error::Scope)?;
            self.check(state)?;
            Ok::<_, Error>((grant, state.initial_view_rights(view)?))
        })??;
        // The exclusive worker and source keep this native material, range,
        // drains and function selection stable across the joint claim.
        if original.deck() != self.deck() {
            return Err(Error::Scope);
        }
        let material = &self.payload;
        let leaf = material.effects.retained(view)?;
        if !material
            .native
            .binding_active(original.binding)
            .ok_or(Error::State)?
        {
            return Err(Error::Busy);
        }
        let range = leaf.as_ref().ok_or(Error::State)?.range();
        let extent = range.start().range(bytes).ok_or(Error::Scope)?;
        if bytes.get() > range.length().get()
            || !Rights::READ_WRITE.covers(rights)
            || !rights.covers(required)
            || (members != RequesterMembers::Peer && !check(*drain, extent))
        {
            return Err(Error::Scope);
        }
        if members != RequesterMembers::Primary {
            let peer = resident.peer.as_mut().ok_or(Error::Scope)?;
            if !peer.ready() || !check(peer.witness(), extent) {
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
            let (_, member, closing) = state.link(original.id())?;
            if member.grant() != Some(grant) || closing {
                return Err(Error::Shut);
            }
            self.check(state)?;
            if state.nest(binding.id())?.phase != Phase::Living {
                return Err(Error::Shut);
            }
            // Close admission before exposing either port. The exclusive
            // source borrow prevents retirement until the issuer returns.
            // Each port records its own drain before the first PCI write.
            run.primary = Outcome::Ready(());
            Ok::<_, Error>(())
        })??;
        let primary = (members != RequesterMembers::Peer).then_some(Port(Member::Primary(
            &mut run.primary,
            &mut resident.control.function,
            *drain,
        )));
        let peer = (members != RequesterMembers::Primary).then(|| {
            Port(Member::Peer(
                resident.peer.as_mut().expect("validated pair"),
            ))
        });
        Ok(open(primary, peer, extent))
    }
}
