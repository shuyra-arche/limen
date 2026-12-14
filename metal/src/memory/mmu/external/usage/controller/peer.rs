//! The second original PCI source, its native command and independent DMA drain.
use super::super::binding::{accepted, confirmed};
use super::{Error, source::RequesterProvider};
use crate::model::{ByteLength, ExternalAddress};
use crate::{
    memory::{
        access::treaty::command::{CommandControl, Direction},
        mmu::treaty::{BindingChange, BindingEffect},
    },
    pci::EcamBusMaster,
};

/// Original PCI enable and DMA drain controls for the second physical member.
#[must_use]
pub struct RequesterPeer {
    pub function: EcamBusMaster<'static>,
    pub driver: &'static mut dyn CommandControl,
}

pub struct Peer {
    pub(crate) control: RequesterPeer,
    pub(crate) input: u32,
    status: Status,
    pending: bool,
}

// A provider may omit the diagnostic identity even while its command is live.
enum Status {
    Idle,
    Pending(Option<Binding>),
    Active(Option<Binding>),
}

/// Read-only identity of the original controller-issued directory entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Binding {
    pub controller: crate::model::PhysicalAddress,
    pub generation: u64,
    pub input: u32,
    pub root: crate::model::PhysicalAddress,
    pub tag: u32,
}

pub(super) enum Native<C: RequesterProvider> {
    Idle,
    Pending(BindingChange<C>),
    Active(C::Binding),
}

impl Peer {
    pub fn function(&self) -> &EcamBusMaster<'static> {
        &self.control.function
    }
    pub fn input(&self) -> u32 {
        self.input
    }
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// Reserve the drain obligation before either member can issue.
    pub fn claim(&mut self) {
        assert!(!self.pending);
        self.pending = true;
    }

    /// # Safety
    /// This member has neither enabled its function nor issued its command.
    pub unsafe fn cancel_unissued(&mut self) {
        assert!(self.pending);
        self.pending = false;
    }

    pub fn into_control(self) -> RequesterPeer {
        assert!(!self.pending && !self.retained());
        self.control
    }

    pub fn new(control: RequesterPeer, input: u32) -> Self {
        Self {
            control,
            input,
            status: Status::Idle,
            pending: false,
        }
    }
    /// A native effect may be retained even when its provider exposes no
    /// diagnostic binding identity.
    pub fn retained(&self) -> bool {
        !matches!(self.status, Status::Idle)
    }

    pub fn binding(&self) -> Option<Binding> {
        match self.status {
            Status::Idle => None,
            Status::Pending(detail) | Status::Active(detail) => detail,
        }
    }

    pub fn ready(&self) -> bool {
        matches!(self.status, Status::Active(_))
    }

    pub fn stopped(&mut self) -> Result<bool, Error> {
        self.control
            .function
            .enabled()
            .map(|v| !v)
            .map_err(|_| Error::State)
    }

    pub fn supports(
        &self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: Direction,
    ) -> bool {
        self.control
            .driver
            .supports(start.get(), bytes.get(), direction)
    }

    pub unsafe fn issue_claimed(
        &mut self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: Direction,
    ) -> Result<(), Error> {
        debug_assert!(self.pending);
        unsafe { self.control.function.enable() }.map_err(|_| Error::State)?;
        if !unsafe {
            self.control
                .driver
                .submit(start.get(), bytes.get(), direction)
        } {
            return Err(Error::State);
        }
        Ok(())
    }

    pub fn drain(&mut self) -> Result<bool, Error> {
        if self.pending {
            if !self.control.driver.drained() {
                return Ok(false);
            }
            self.control.function.stop().map_err(|_| Error::State)?;
            self.pending = false;
        }
        self.stopped()
    }
}

impl<C: RequesterProvider> Native<C> {
    pub(super) fn advance_bound(
        &mut self,
        peer: &mut Peer,
        controller: &mut C,
        primary: C::Binding,
        closing: bool,
    ) -> Result<bool, Error> {
        let result = self.advance(controller, primary, peer.input, closing);
        peer.status = match self {
            Self::Idle => Status::Idle,
            Self::Pending(change) => Status::Pending(C::describe(change.effect().binding())),
            Self::Active(binding) => Status::Active(C::describe(*binding)),
        };
        match result {
            Err(error) if error == C::busy() => Ok(false),
            other => other.map_err(|error| Error::Provider(C::report(error))),
        }
    }

    fn advance(
        &mut self,
        controller: &mut C,
        primary: C::Binding,
        input: u32,
        closing: bool,
    ) -> Result<bool, C::Error> {
        match *self {
            Native::Idle if closing => return Ok(true),
            Native::Idle => {
                let target = C::peer_context(primary, input)?;
                let (change, result) = accepted::<C>(unsafe { controller.begin_binding(target) })?;
                assert!(matches!(change.effect(), BindingEffect::Bound(_)));
                *self = Native::Pending(change);
                result?;
            }
            Native::Active(_) if !closing => return Ok(true),
            Native::Active(binding) => {
                let (change, result) =
                    accepted::<C>(unsafe { controller.begin_retirement(binding) })?;
                assert!(change.effect() == BindingEffect::Unbound(binding));
                *self = Native::Pending(change);
                result?;
            }
            Native::Pending(change) => match confirmed(controller, change)? {
                BindingEffect::Bound(binding) => *self = Native::Active(binding),
                BindingEffect::Unbound(_) => *self = Native::Idle,
                BindingEffect::Refreshed(_, _) => unreachable!("unexpected peer refresh"),
            },
        }
        Ok(false)
    }
}
