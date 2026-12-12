//! A fixed pair of independently stopped RIDs in one translated source group.
//! Both bindings use the original Context root and tag. The second directory
//! use must return before its primary owner can withdraw and return the tree.
use super::link::*;
use super::{Error, RequesterAssociation, RequesterControl, RequesterSlot};
use metal::description::treaty::devicetree::{DeviceTree, NodeId};
use metal::memory::mmu::external::usage::controller::peer::Binding;
use metal::memory::mmu::treaty::external::peer::Peer;
pub use metal::memory::mmu::treaty::external::peer::RequesterPeer;
use metal::memory::mmu::treaty::external::source::SourceProvider;

/// State owned by the original source during its binding. The peer's binding
/// identifies its separately retained directory generation on this controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterPairObservation {
    pub peer: Option<Binding>,
    pub pending: [bool; 2],
}

impl RequesterSlot {
    /// Form the complete group before exposing its stable source identity or
    /// issuing any physical audience. Membership is immutable thereafter.
    ///
    /// # Safety
    /// Own the complete fixed hardware group, its two exclusive original
    /// functions and both drain paths. Meet `admit` and `attach_command` for
    /// both members, including all alias, routing and hotplug restrictions.
    pub unsafe fn with_peer(
        mut self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requesters: [u16; 2],
        mut peer: RequesterPeer,
    ) -> Result<Self, (Self, RequesterPeer, Error)> {
        let result = (|| {
            let local = self.0.get_mut().as_mut().ok_or(Error::Gone)?;
            if local.phase == SourcePhase::Closing || local.peer.is_some() {
                return Err(Error::State);
            }
            if local
                .control
                .peer_route(tree, host, requesters[0], &local.control.function)
                != Ok(local.input)
            {
                return Err(Error::Scope);
            }
            let input = local
                .control
                .peer_route(tree, host, requesters[1], &peer.function)?;
            if input == local.input || peer.function.physical() == local.control.function.physical()
            {
                return Err(Error::Scope);
            }
            if peer.function.enabled().map_err(|_| Error::State)? {
                return Err(Error::Busy);
            }
            self.qualification().while_open(|| Ok(input))
        })();
        match result {
            Ok(input) => {
                self.0.get_mut().as_mut().expect("qualified source").peer =
                    Some(Peer::new(peer, input));
                Ok(self)
            }
            Err(error) => Err((self, peer, error)),
        }
    }

    /// Recheck both exact routes while the old complete group remains owned.
    pub fn recheck_pair(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requesters: [u16; 2],
    ) -> Result<(), Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = slot.as_mut().ok_or(Error::Gone)?;
        if local.phase == SourcePhase::Closing {
            return Err(Error::Shut);
        }
        let Some(peer) = local.peer.as_ref() else {
            local.close();
            return Err(Error::Scope);
        };
        if local
            .control
            .peer_route(tree, host, requesters[0], &local.control.function)
            == Ok(local.input)
            && local
                .control
                .peer_route(tree, host, requesters[1], peer.function())
                == Ok(peer.input())
        {
            return Ok(());
        }
        local.close();
        Err(Error::Scope)
    }

    /// Bounded source-owner discovery independent of the original issuer.
    pub fn observe_pair(
        &self,
        original: RequesterAssociation,
    ) -> Result<RequesterPairObservation, Error> {
        let slot = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let local = slot.as_ref().ok_or(Error::Gone)?;
        let current = local
            .position
            .association()
            .filter(|a| a.original == original)
            .ok_or(Error::Gone)?;
        let peer = local.peer.as_ref().ok_or(Error::Scope)?;
        let binding = peer.binding();
        Ok(RequesterPairObservation {
            peer: binding,
            pending: [current.command_pending, peer.pending()],
        })
    }

    /// Return both actual original stop controls only after all bindings,
    /// native commands, exclusions and continuous source uses have retired.
    pub fn reclaim_pair<C: SourceProvider>(
        &self,
    ) -> Result<(RequesterControl<C>, RequesterPeer), Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = slot.as_ref().ok_or(Error::Gone)?;
        let peer = local.peer.as_ref().ok_or(Error::Scope)?;
        if local.guarded_nest.is_some()
            || local.position.association().is_some()
            || local.command.is_some()
            || local.position.reservation().is_some()
            || peer.pending()
            || peer.binding().is_some()
        {
            return Err(Error::Busy);
        }
        if !C::matches(&local.control.controller) {
            return Err(Error::Scope);
        }
        let local = slot.take().expect("checked group");
        let controller = C::recover(local.control.controller)
            .ok()
            .expect("original group controller");
        Ok((
            RequesterControl {
                controller,
                function: local.control.function,
            },
            local.peer.expect("original peer").into_control(),
        ))
    }
}
