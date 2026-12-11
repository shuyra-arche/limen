//! Retain the original tree until its native directory and withdrawal settle.
use super::{Format, Root, TreeBinding};
use crate::metal::memory::mmu::{
    external::iommu::{Binding, Command, Controller, Error, Refresh, translation::Sv39},
    table::{RootAddress, TableId},
    treaty::{BindingCommand, BindingEffect, BindingProgress, BindingRejection, TableMaterial},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsagePhase<I> {
    Publishing(I),
    Active,
    Withdrawing(I),
    Withdrawn,
}

/// One frozen tree and its controller-issued identity. An uncertain native
/// submission or observation leaves the original change in this owner.
#[must_use]
pub struct Usage<M: TableMaterial, F: Format, B, R, I> {
    tree: Root<M, F>,
    state: State<B, R, I>,
}

#[derive(Clone, Copy)]
enum State<B, R, I> {
    Publishing(BindingCommand<B, R, I>),
    Active(B),
    Withdrawing(BindingCommand<B, R, I>),
    Withdrawn(B),
}

impl<M: TableMaterial, F: Format> Root<M, F> {
    /// # Safety
    /// Keep the original requester and domain quiescent across publication.
    /// Retain all routing, DMA and cache obligations through final settlement.
    pub unsafe fn begin_native<C: TreeBinding<Format = F>>(
        self,
        controller: &mut C,
        address: &RootAddress,
        requester: u32,
        tag: u32,
    ) -> Result<Usage<M, F, C::Binding, C::Refresh, C::Command>, (Self, C::Error)> {
        if !address.matches(self.id()) {
            return Err((self, C::stale()));
        }
        let context = match controller.tree_context(
            self.format(),
            address.physical().get(),
            requester,
            tag,
        ) {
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
        Ok(Usage {
            tree: self,
            state: State::Publishing(change),
        })
    }
}

impl<M: TableMaterial, F: Format, B: Copy + Eq, R: Copy + Eq, I: Copy + Eq> Usage<M, F, B, R, I> {
    pub fn tree_id(&self) -> TableId {
        self.tree.id()
    }
    pub fn binding(&self) -> B {
        match self.state {
            State::Active(binding) | State::Withdrawn(binding) => binding,
            State::Publishing(change) | State::Withdrawing(change) => change.effect().binding(),
        }
    }
    pub fn phase(&self) -> UsagePhase<I> {
        match self.state {
            State::Publishing(change) => UsagePhase::Publishing(change.command()),
            State::Withdrawing(change) => UsagePhase::Withdrawing(change.command()),
            State::Active(_) => UsagePhase::Active,
            State::Withdrawn(_) => UsagePhase::Withdrawn,
        }
    }

    /// Observe only the retained command. An inconclusive observation changes
    /// neither the requested phase nor the original tree ownership.
    pub fn observe_native<C>(&mut self, controller: &mut C) -> Result<UsagePhase<I>, C::Error>
    where
        C: TreeBinding<Format = F, Binding = B, Refresh = R, Command = I>,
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
        C: TreeBinding<Format = F, Binding = B, Refresh = R, Command = I>,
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

    pub fn into_withdrawn_tree(self) -> Result<Root<M, F>, Self> {
        if matches!(self.state, State::Withdrawn(_)) {
            Ok(self.tree)
        } else {
            Err(self)
        }
    }
}

impl<M: TableMaterial> Root<M, Sv39> {
    /// # Safety
    /// Meet the native Sv39 binding contract and retain the original requester.
    pub unsafe fn begin_binding(
        self,
        controller: &mut Controller<'_>,
        address: &RootAddress,
        device: u32,
        pscid: u32,
    ) -> Result<Usage<M, Sv39, Binding, Refresh, Command>, (Self, Error)> {
        unsafe { self.begin_native(controller, address, device, pscid) }
    }
}

impl<M: TableMaterial> Usage<M, Sv39, Binding, Refresh, Command> {
    pub fn observe(
        &mut self,
        controller: &mut Controller<'_>,
    ) -> Result<UsagePhase<Command>, Error> {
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
