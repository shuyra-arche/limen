use super::super::supervisor::{Cause, Reception};
use super::Error;
use crate::processor::treaty::{Interrupt, can_switch, wait_for_interrupt};

/// The retained observations of one idle check and optional local WFI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wake {
    Ready,
    Pending,
    Recheck,
}

/// The original Hart's supervisor software-interrupt line.
#[must_use]
pub struct Receiver(Reception);

impl Receiver {
    /// # Safety
    /// The executing Hart grants this receiver exclusive SSIE/SSIP control.
    /// The actual IRQ entry is ready, ordinary interrupts are masked, and all
    /// older notifications and concurrent configuration are excluded.
    pub unsafe fn admit(hart: usize) -> Result<Self, Error> {
        let hart = u64::try_from(hart).map_err(|_| Error::Scope)?;
        unsafe { Reception::admit_software(hart) }
            .map(Self)
            .map_err(|_| Error::Scope)
    }

    fn current(&self) -> Result<(), Error> {
        self.0.valid().then_some(()).ok_or(Error::Scope)
    }

    pub fn open(&mut self) -> Result<(), Error> {
        self.current()?;
        unsafe { self.0.set(true) };
        self.0.enabled().then_some(()).ok_or(Error::Unconfirmed)
    }

    pub fn pending(&self) -> Result<bool, Error> {
        self.current()?;
        Ok(self.0.pending())
    }

    /// Consult the original work owner, then wait once with this software
    /// reception enabled and supervisor IRQ dispatch masked. Both a pending
    /// hint and a return without a hint leave the ready decision to the caller.
    ///
    /// # Safety
    /// WFI must be permitted in the selected supervisor execution profile.
    /// Any work that can become the only progress obligation after `ready`
    /// returns false remains discoverable and has a live wake path through
    /// this receiver or another admitted source throughout the wait. No
    /// ordinary protection or private owner borrow may depend on this processor
    /// before it becomes runnable again. `ready` must be a bounded observation.
    pub unsafe fn wait(&self, mut ready: impl FnMut() -> bool) -> Result<Wake, Error> {
        self.current()?;
        if !self.0.enabled() || !can_switch() {
            return Err(Error::Busy);
        }
        if ready() {
            return Ok(Wake::Ready);
        }
        if self.0.pending() {
            return Ok(Wake::Pending);
        }

        // Locally enabled pending interrupts wake WFI regardless of SIE.
        // No IRQ handler can consume the only hint in this window. WFI may
        // also return without an interrupt, so recheck the original owners.
        if !unsafe { wait_for_interrupt() } {
            return Err(Error::Busy);
        }

        if ready() {
            Ok(Wake::Ready)
        } else if self.0.pending() {
            Ok(Wake::Pending)
        } else {
            Ok(Wake::Recheck)
        }
    }

    /// Clear a pending doorbell. Multiple sends can share the same bit.
    /// A concurrent notification can reassert it before observation and must
    /// be handled via the original mailbox protocol.
    pub fn acknowledge(&mut self) -> Result<(), Error> {
        self.current()?;
        self.acknowledge_pending()
    }

    /// Clear the same admitted software line from its actual trap layer.
    pub fn acknowledge_interrupt(&mut self, interrupt: &Interrupt<'_>) -> Result<(), Error> {
        if interrupt.cause() != Cause::Software
            || interrupt.processor().get() as u64 != self.0.hart()
        {
            return Err(Error::Scope);
        }
        self.acknowledge_pending()
    }

    fn acknowledge_pending(&mut self) -> Result<(), Error> {
        if !self.0.pending() {
            return Err(Error::Busy);
        }
        self.0.clear_software();
        if self.0.pending() {
            Err(Error::Unconfirmed)
        } else {
            Ok(())
        }
    }

    /// Mask this hart's original reception without clearing a pending hint.
    /// The original mailbox owner remains responsible for its work and hint.
    pub(crate) fn mask(&mut self) -> Result<(), Error> {
        self.current()?;
        unsafe { self.0.set(false) };
        if self.0.enabled() {
            Err(Error::Unconfirmed)
        } else {
            Ok(())
        }
    }

    /// # Safety
    /// Exclude new sends and retain any already-published mailbox work.
    /// Confirm that the receiver is shut without discarding a pending IRQ.
    pub unsafe fn shut(&mut self) -> Result<(), Error> {
        if self.pending()? {
            return Err(Error::Busy);
        }
        self.mask()
    }
}
