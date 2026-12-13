//! Native SBI notification issuance and supervisor software reception.

use metal::{
    firmware::treaty::sbi::{HartService, IpiService},
    interrupt::treaty::{Issuance, NotifyProcessor},
    processor::{description::riscv64::cpu::RiscvCpus, treaty::try_current_processor},
};

use super::{Error, Record, SendState, Source, Target};

/// One source Hart's SBI doorbell endpoint. SBI admission covers only the
/// sending operation. The destination owns the delivery and any work notice.
pub struct Sender<'state, 'tree> {
    source: Source<'tree>,
    state: &'state mut SendState<'tree>,
    harts: HartService,
    interrupts: IpiService,
}

/// A borrow of the sender bound to the original ready remote receiver.
pub struct IpiRoute<'a, 'state, 'tree> {
    owner: &'a mut Sender<'state, 'tree>,
    target: &'a Target<'tree>,
}

/// The exact original firmware CPU scope, sender, destination and issue round.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IpiIssue<'tree> {
    source: Source<'tree>,
    hart: usize,
    round: u64,
}

impl<'tree> IpiIssue<'tree> {
    fn new(source: Source<'tree>, record: Record) -> Self {
        Self {
            source,
            hart: record.hart,
            round: record.round,
        }
    }
}

unsafe impl<'tree> NotifyProcessor for IpiRoute<'_, '_, 'tree> {
    type Error = Error;
    type Issue = IpiIssue<'tree>;

    fn notify(&mut self) -> Result<Issuance<Self::Issue, Error>, Error> {
        self.owner.notify(self.target)
    }

    fn pending(&self) -> Result<Option<Self::Issue>, Error> {
        self.owner.check_source()?;
        Ok(self
            .owner
            .state
            .pending(self.target.hart)?
            .map(|record| IpiIssue::new(self.owner.source, record)))
    }

    fn confirm(&mut self, original: Self::Issue) -> Result<Issuance<Self::Issue, Error>, Error> {
        self.owner.check_source()?;
        let record = self
            .owner
            .state
            .pending(self.target.hart)?
            .ok_or(Error::Busy)?;
        if IpiIssue::new(self.owner.source, record) != original {
            return Err(Error::Busy);
        }
        // The SBI IPI service has no readback for a failed ecall. In particular
        // a receiver rechecking published work cannot attribute coalesced
        // interrupts to this individual issue.
        Ok(match record.error {
            Some(error) => Issuance::Unconfirmed(original, Error::Firmware(error)),
            None => Issuance::Pending(original),
        })
    }
}

impl<'state, 'tree> Sender<'state, 'tree> {
    /// # Safety
    /// The actual sending Hart owner supplies its one resident record.
    /// Preserve it across sender drops and re-admissions, including after
    /// uncertain effects. Only a never-used native source starts fresh.
    /// Exclude any independent issuer for the same source.
    pub unsafe fn bind(
        cpus: &RiscvCpus<'tree>,
        hart: usize,
        state: &'state mut SendState<'tree>,
        harts: HartService,
        interrupts: IpiService,
    ) -> Result<Self, Error> {
        if try_current_processor().is_none_or(|current| current.get() != hart) {
            return Err(Error::Scope);
        }
        if !cpus.cpu(hart as u64).is_some_and(|cpu| cpu.enabled()) {
            return Err(Error::Scope);
        }
        let source = Source {
            scope: cpus.source(),
            hart,
        };
        state.admit(source)?;
        Ok(Self {
            source,
            state,
            harts,
            interrupts,
        })
    }

    /// # Safety
    /// If the destination passes the native scope checks, it must be the
    /// original ready receiver for the caller's published work. Keep that
    /// Hart participation and line live through any pending issue and receipt.
    pub unsafe fn bind_ipi<'a>(
        &'a mut self,
        target: &'a Target<'tree>,
    ) -> Result<IpiRoute<'a, 'state, 'tree>, Error> {
        self.check_scope(target)?;
        if self.state.pending(target.hart)?.is_none() && !self.harts.started(target.hart) {
            return Err(Error::Scope);
        }
        Ok(IpiRoute {
            owner: self,
            target,
        })
    }

    fn check_source(&self) -> Result<(), Error> {
        if try_current_processor().is_some_and(|hart| hart.get() == self.source.hart) {
            Ok(())
        } else {
            Err(Error::Scope)
        }
    }

    fn check_scope(&self, target: &Target<'tree>) -> Result<(), Error> {
        self.check_source()?;
        if target.scope == self.source.scope && target.hart != self.source.hart {
            Ok(())
        } else {
            Err(Error::Scope)
        }
    }

    /// Deliver an idempotent notification to the exact checked destination.
    /// A firmware failure leaves delivery unknown. SBI success reports sending,
    /// while the receiver owns the separately observed pending bit. Publish any
    /// work to the receiver's synchronized mailbox before calling this method.
    fn notify(
        &mut self,
        target: &Target<'tree>,
    ) -> Result<Issuance<IpiIssue<'tree>, Error>, Error> {
        self.check_scope(target)?;
        if !self.harts.started(target.hart) {
            return Err(Error::Scope);
        }
        let record = self.state.begin(target.hart)?;
        let original = IpiIssue::new(self.source, record);
        let result = unsafe { self.interrupts.send(target.hart) };
        self.state.finish(result);
        Ok(match result {
            Ok(()) => Issuance::Confirmed(original),
            Err(error) => Issuance::Unconfirmed(original, Error::Firmware(error)),
        })
    }
}
