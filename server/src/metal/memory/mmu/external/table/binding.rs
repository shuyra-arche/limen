//! Retain the original tree until its native directory and withdrawal settle.
use super::{DeviceBinding, DeviceFormat, FrozenTree};
use crate::metal::memory::mmu::{
    external::iommu::{Binding, Command, Controller, Error, Refresh, translation::Sv39},
    table::TableId,
    treaty::{BindingCommand, BindingEffect, BindingProgress, BindingRejection, TableMaterial},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeUsePhase<I = Command> {
    Publishing(I),
    Active,
    Withdrawing(I),
    Withdrawn,
}

/// One frozen tree and its controller-issued identity. An uncertain native
/// submission or observation leaves the original change in this owner.
#[must_use]
pub struct TreeUse<M: TableMaterial, F: DeviceFormat = Sv39, B = Binding, R = Refresh, I = Command>
{
    tree: FrozenTree<M, F>,
    state: State<B, R, I>,
}

#[derive(Clone, Copy)]
enum State<B, R, I> {
    Publishing(BindingCommand<B, R, I>),
    Active(B),
    Withdrawing(BindingCommand<B, R, I>),
    Withdrawn(B),
}

impl<M: TableMaterial, F: DeviceFormat> FrozenTree<M, F> {
    /// # Safety
    /// Keep the original requester and domain quiescent across publication.
    /// Retain all routing, DMA and cache obligations through final settlement.
    pub unsafe fn begin_native<C: DeviceBinding<Format = F>>(
        self,
        controller: &mut C,
        requester: u32,
        tag: u32,
    ) -> Result<TreeUse<M, F, C::Binding, C::Refresh, C::Command>, (Self, C::Error)> {
        let context = match controller.tree_context(self.format(), self.physical(), requester, tag)
        {
            Ok(context) => context,
            Err(error) => return Err((self, error)),
        };
        let change = match unsafe { controller.begin_binding(context) } {
            Ok(change) | Err(BindingRejection::Unconfirmed { change, .. }) => change,
            Err(BindingRejection::Rejected(error)) => return Err((self, error)),
        };
        let BindingEffect::Bound(_) = change.effect() else {
            unreachable!("native publication names its bound requester")
        };
        Ok(TreeUse {
            tree: self,
            state: State::Publishing(change),
        })
    }
}

impl<M: TableMaterial, F: DeviceFormat, B: Copy + Eq, R: Copy + Eq, I: Copy + Eq>
    TreeUse<M, F, B, R, I>
{
    pub fn tree_id(&self) -> TableId {
        self.tree.id()
    }
    pub fn binding(&self) -> B {
        match self.state {
            State::Active(binding) | State::Withdrawn(binding) => binding,
            State::Publishing(change) | State::Withdrawing(change) => change.effect().binding(),
        }
    }
    pub fn phase(&self) -> TreeUsePhase<I> {
        match self.state {
            State::Publishing(change) => TreeUsePhase::Publishing(change.command()),
            State::Withdrawing(change) => TreeUsePhase::Withdrawing(change.command()),
            State::Active(_) => TreeUsePhase::Active,
            State::Withdrawn(_) => TreeUsePhase::Withdrawn,
        }
    }

    /// Observe only the retained command. An inconclusive observation changes
    /// neither the requested phase nor the original tree ownership.
    pub fn observe_native<C>(&mut self, controller: &mut C) -> Result<TreeUsePhase<I>, C::Error>
    where
        C: DeviceBinding<Format = F, Binding = B, Refresh = R, Command = I>,
    {
        let change = match self.state {
            State::Publishing(change) | State::Withdrawing(change) => change,
            _ => return Ok(self.phase()),
        };
        match controller.observe_change(change) {
            BindingProgress::Pending => return Err(C::busy()),
            BindingProgress::Stale => return Err(C::stale()),
            BindingProgress::Unconfirmed(error) => return Err(error),
            BindingProgress::Confirmed(effect) => {
                assert!(effect == change.effect());
                self.state = match effect {
                    BindingEffect::Bound(binding) => State::Active(binding),
                    BindingEffect::Unbound(binding) => State::Withdrawn(binding),
                    BindingEffect::Refreshed(_, _) => unreachable!("unexpected tree refresh"),
                };
            }
        }
        Ok(self.phase())
    }

    /// # Safety
    /// Stop and drain the original requester and exclude all conflicting
    /// publications and native cache users until the exact withdrawal confirms.
    pub unsafe fn withdraw_native<C>(&mut self, controller: &mut C) -> Result<(), C::Error>
    where
        C: DeviceBinding<Format = F, Binding = B, Refresh = R, Command = I>,
    {
        let State::Active(binding) = self.state else {
            return Err(C::busy());
        };
        let (change, result) = match unsafe { controller.begin_retirement(binding) } {
            Ok(change) => (change, Ok(())),
            Err(BindingRejection::Unconfirmed { change, error }) => (change, Err(error)),
            Err(BindingRejection::Rejected(error)) => return Err(error),
        };
        assert!(change.effect() == BindingEffect::Unbound(binding));
        self.state = State::Withdrawing(change);
        result
    }

    pub fn into_withdrawn_tree(self) -> Result<FrozenTree<M, F>, Self> {
        if matches!(self.state, State::Withdrawn(_)) {
            Ok(self.tree)
        } else {
            Err(self)
        }
    }
}

impl<M: TableMaterial> FrozenTree<M> {
    /// # Safety
    /// Meet the native Sv39 binding contract and retain the original requester.
    pub unsafe fn begin_binding(
        self,
        controller: &mut Controller<'_>,
        device: u32,
        pscid: u32,
    ) -> Result<TreeUse<M>, (Self, Error)> {
        unsafe { self.begin_native(controller, device, pscid) }
    }
}

impl<M: TableMaterial> TreeUse<M> {
    pub fn observe(&mut self, controller: &mut Controller<'_>) -> Result<TreeUsePhase, Error> {
        self.observe_native(controller)
    }

    /// # Safety
    /// Stop the original requester and satisfy its native withdrawal contract.
    pub unsafe fn begin_withdrawal(
        &mut self,
        controller: &mut Controller<'_>,
    ) -> Result<(), Error> {
        unsafe { self.withdraw_native(controller) }
    }
}
