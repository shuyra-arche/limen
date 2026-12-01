//! Exclusive admission of a stopped PCI function into an empty device Context.
use super::{
    ContextId, ContextPermit, ContextRights, Error, Identity, LocalNest, Material, Nest, NestId,
    Phase, TurnMode,
};
use crate::{
    basis::pend::{self, HOLDING_TURNS, HoldingAccess, Registration, UseTarget},
    metal::{
        identity::treaty::Key,
        memory::mmu::external::iommu::{self, Binding, Controller, table::TreeUsePhase},
        platform::{
            description::treaty::devicetree::{DeviceTree, NodeId},
            pci::EcamBusMaster,
        },
        sync::treaty::TurnWorkspace,
    },
};
use core::{cell::RefCell, num::NonZeroUsize, ptr};

/// The source owner retains both independent controls. The first supported
/// profile dedicates this controller to the slot until it is reclaimed.
pub struct RequesterControl {
    pub controller: Controller<'static>,
    pub function: EcamBusMaster<'static>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterAssociation {
    pub context: ContextId,
    pub binding: Binding,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequesterProgress {
    Pending,
    Installed,
    Returned,
}

/// Names the original resident control slot for bounded worker discovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterSlotId(NonZeroUsize);

#[derive(Clone, Copy)]
struct Association {
    original: RequesterAssociation,
    withdrawing: bool,
}

/// The Nest side of the exact stopped association. At most one source
/// occupies this Context, and each continuous bind has its own Pend ordinal.
#[derive(Clone, Copy)]
pub(super) struct Member {
    source: RequesterSlotId,
    grant: Option<Registration>,
    revoking: bool,
}

impl super::super::State {
    pub(in super::super) fn revoke_requester(
        &mut self,
        nest: NestId,
        target: UseTarget,
        grant: Registration,
    ) -> Result<bool, Error> {
        let Some(key) = nest.use_identity::<RequesterAssociation>(target) else {
            return Ok(false);
        };
        let member = self
            .additional(ContextId(Identity::Additional(key)))?
            .requester
            .as_mut()
            .filter(|member| member.grant == Some(grant))
            .ok_or(Error::Scope)?;
        member.revoking = true;
        Ok(true)
    }
}

struct Resident {
    control: RequesterControl,
    input: u32,
    current: Option<Association>,
}

/// Prepaid original stop and directory controls retained independently of
/// Context holdings. This slot is local to its trusted device worker.
pub struct RequesterSlot(RefCell<Option<Resident>>);

impl RequesterSlot {
    /// # Safety
    /// Own this complete physical isolation group. Exclude hotplug, reset,
    /// alternate routing, source spoofing, peer paths, ATS and passthrough.
    /// Settle all earlier requests, caches and fabric transactions. Preserve
    /// these guarantees until reclaim. The slot keeps the source stopped.
    pub unsafe fn admit(
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requester: u16,
        mut control: RequesterControl,
    ) -> Result<Self, (RequesterControl, Error)> {
        let mut validate = || -> Result<u32, Error> {
            let host = tree.node(host).ok_or(Error::Scope)?;
            let route = host
                .pci_singleton_iommu_route(requester)
                .map_err(|_| Error::Scope)?
                .ok_or(Error::Scope)?;
            let config = host
                .pci_ecam_function(requester)
                .map_err(|_| Error::Scope)?;
            let registers = tree
                .node(route.controller)
                .and_then(|node| iommu::registers(node).ok().flatten())
                .ok_or(Error::Scope)?;
            if config != control.function.physical() || registers != control.controller.registers()
            {
                return Err(Error::Scope);
            }
            if control.function.enabled().map_err(|_| Error::State)? {
                return Err(Error::Busy);
            }
            Ok(route.input)
        };
        match validate() {
            Ok(input) => Ok(Self(RefCell::new(Some(Resident {
                control,
                input,
                current: None,
            })))),
            Err(e) => Err((control, e)),
        }
    }

    pub fn id(&'static self) -> RequesterSlotId {
        RequesterSlotId(NonZeroUsize::new(ptr::from_ref(self).addr()).expect("resident source"))
    }

    pub fn association(&self) -> Result<Option<RequesterAssociation>, Error> {
        Ok(self
            .0
            .try_borrow()
            .map_err(|_| Error::Busy)?
            .as_ref()
            .ok_or(Error::Gone)?
            .current
            .map(|association| association.original))
    }

    /// Close the original source association. The device worker advances the
    /// original native command even if the initiating caller leaves.
    pub fn begin_unbind(&self, original: RequesterAssociation) -> Result<(), Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let association = local
            .as_mut()
            .and_then(|resident| resident.current.as_mut())
            .filter(|a| a.original == original)
            .ok_or(Error::Gone)?;
        association.withdrawing = true;
        Ok(())
    }

    /// Recover the original independent controls only after the last binding
    /// has returned its exact tree. Reclamation permanently closes this slot.
    pub fn reclaim(&self) -> Result<RequesterControl, Error> {
        let mut local = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        if local.as_ref().ok_or(Error::Gone)?.current.is_some() {
            return Err(Error::Busy);
        }
        Ok(local.take().expect("checked controls").control)
    }
}

impl Nest {
    /// Bounded discovery even after the initiating Context holding is gone.
    pub fn context_requester(&self, context: ContextId) -> Result<Option<RequesterSlotId>, Error> {
        self.state.acquire(|state| {
            Ok(state
                .additional(context)?
                .requester
                .map(|member| member.source))
        })?
    }
}

impl LocalNest<'_, '_> {
    /// The exclusive, previously qualified source and the complete target
    /// holding chain admit one original binding. The source stays stopped.
    pub fn bind_requester(
        &mut self,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(context, permit, source, pscid, false, mode)
    }

    /// Keep the original BindRequester grant registered through native
    /// withdrawal. Closing any ancestor also withdraws a late installation.
    pub fn bind_requester_continuous(
        &mut self,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        self.bind_stopped(context, permit, source, pscid, true, mode)
    }

    fn bind_stopped(
        &mut self,
        context: ContextId,
        permit: HoldingAccess<ContextPermit>,
        source: &'static RequesterSlot,
        pscid: u32,
        continuous: bool,
        mode: TurnMode,
    ) -> Result<RequesterAssociation, Error> {
        if context.nest() != self.id() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.current.is_some() {
            return Err(Error::Busy);
        }
        if local.control.function.enabled().map_err(|_| Error::State)? {
            return Err(Error::Busy);
        }
        let nesting = self.binding;
        let mut space = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
        let mut plan = space.plan();
        plan.insert(nesting.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if grant.id != context || !grant.rights.covers(ContextRights::BindRequester) {
                return Err(Error::Scope);
            }
            let state = held.access(nesting.state()).expect("original Nest");
            if state.record(context.nest())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let record = state.additional(context)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let key = context.directory_position().ok_or(Error::Scope)?;
            let edge = if continuous {
                let target = NestId::use_target::<RequesterAssociation>(Key::new(
                    context.nest(),
                    key.slot(),
                    key.generation(),
                ));
                Some(permit.prepare_use(held, target).map_err(Error::Pend)?)
            } else {
                None
            };
            let slot = &mut self.context_material.as_mut().expect("published Contexts")
                [key.slot().index()];
            if !matches!(slot, Some(Material::Device(_, None))) {
                return Err(Error::State);
            }
            let Some(Material::Device(tree, None)) = slot.take() else {
                unreachable!()
            };
            // Every tree in this state is empty and idle. The native owner
            // reserves its exact command and directory position before writing.
            match unsafe { tree.begin_binding(&mut local.control.controller, local.input, pscid) } {
                Ok(usage) => {
                    let original = RequesterAssociation {
                        context,
                        binding: usage.binding(),
                    };
                    *slot = Some(Material::DeviceBound(usage));
                    let grant = edge.map(|prepared| prepared.publish(held));
                    let state = held.access(nesting.state()).expect("original Nest");
                    state
                        .additional(context)
                        .expect("validated Context")
                        .requester = Some(Member {
                        source: source.id(),
                        grant,
                        revoking: false,
                    });
                    local.current = Some(Association {
                        original,
                        withdrawing: false,
                    });
                    Ok(original)
                }
                Err((tree, e)) => {
                    *slot = Some(Material::Device(tree, None));
                    Err(Error::Iommu(e))
                }
            }
        })?
    }

    /// Observe one native command or start withdrawal. Closing either the
    /// Context or its parent forces withdrawal even if publication was late.
    pub fn advance_requester(
        &mut self,
        original: RequesterAssociation,
        source: &'static RequesterSlot,
        mode: TurnMode,
    ) -> Result<RequesterProgress, Error> {
        if original.context.nest() != self.id() {
            return Err(Error::Scope);
        }
        let mut inner = source.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = inner.as_mut().ok_or(Error::Gone)?;
        if local.current.map(|a| a.original) != Some(original) {
            return Err(Error::Gone);
        }
        let context = original.context;
        let nesting = self.binding;
        if local.control.function.enabled().map_err(|_| Error::State)? {
            return Err(Error::Busy);
        }
        let grant = nesting.state().acquire(|state| {
            let member = state.additional(context)?.requester.ok_or(Error::Gone)?;
            if member.source != source.id() {
                return Err(Error::Scope);
            }
            Ok(member.grant)
        })??;
        let mut space = TurnWorkspace::<{ 1 + pend::MAX_DEPTH }>::new();
        let mut plan = space.plan();
        plan.insert(nesting.state()).expect("original Nest");
        if let Some(grant) = grant {
            grant.plan_admission(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            let open = match grant
                .map(|original| original.check_admission(held))
                .transpose()
            {
                Ok(_) => true,
                Err(pend::Error::Revoked) => false,
                Err(error) => return Err(Error::Pend(error)),
            };
            let state = held.access(nesting.state()).expect("original Nest");
            let parent = state.record(context.nest())?.phase;
            let record = state.additional(context)?;
            let member = record.requester.ok_or(Error::Gone)?;
            if member.source != source.id() || member.grant != grant {
                return Err(Error::Scope);
            }
            let key = context.directory_position().ok_or(Error::Scope)?;
            let slot = &mut self.context_material.as_mut().expect("published Contexts")
                [key.slot().index()];
            let Some(Material::DeviceBound(usage)) = slot.as_mut() else {
                return Err(Error::State);
            };
            assert_eq!(usage.binding(), original.binding);
            let association = local.current.as_mut().expect("checked source association");
            association.withdrawing |= !open
                || member.revoking
                || parent != Phase::Open
                || record.view.phase != Phase::Open;
            let controller = &mut local.control.controller;
            let phase = match usage.observe(controller) {
                Ok(phase) => phase,
                Err(iommu::Error::Busy) => return Ok(RequesterProgress::Pending),
                Err(error) => return Err(Error::Iommu(error)),
            };
            match phase {
                TreeUsePhase::Active if association.withdrawing => {
                    // Since admission nobody could enable this function. The
                    // original source owner had already settled its prior work.
                    unsafe { usage.begin_withdrawal(controller) }.map_err(Error::Iommu)?;
                    Ok(RequesterProgress::Pending)
                }
                TreeUsePhase::Active => Ok(RequesterProgress::Installed),
                TreeUsePhase::Withdrawn => {
                    let Some(Material::DeviceBound(usage)) = slot.take() else {
                        unreachable!()
                    };
                    *slot = Some(Material::Device(
                        usage
                            .into_withdrawn_tree()
                            .ok()
                            .expect("confirmed withdrawal"),
                        None,
                    ));
                    record.requester = None;
                    if let Some(grant) = grant {
                        grant
                            .unregister(held)
                            .expect("original requester registration");
                    }
                    local.current = None;
                    Ok(RequesterProgress::Returned)
                }
                _ => Ok(RequesterProgress::Pending),
            }
        })?
    }
}
