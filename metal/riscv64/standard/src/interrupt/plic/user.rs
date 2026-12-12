//! Lend the admitted PLIC context to a User window without duplicating its state.
use super::{Access, Controller, Destination, Failure, Receiver};
use metal::{
    interrupt::riscv64::{
        external::{
            Barrier,
            controller::{UserAccess, UserController, UserReceiver},
        },
        internal::supervisor::Reception,
    },
    memory::access::treaty::register::RegisterWindow,
};

unsafe impl UserController for Controller<'static, 'static> {
    type Destination = Destination<'static>;
    type Access<'a> = Access<'a, 'static, 'static>;
    fn index(destination: Self::Destination) -> usize {
        destination.number()
    }
    unsafe fn access<'a>(
        &'a mut self,
        mapping: &'a mut RegisterWindow<'_>,
        barrier: Barrier,
    ) -> Result<Self::Access<'a>, Failure> {
        unsafe { Controller::access(self, mapping, barrier) }
    }
}
unsafe impl<'access> UserAccess for Access<'access, 'static, 'static> {
    type Destination = Destination<'static>;
    type Receiver<'a>
        = Receiver<'a, 'access, 'static, 'static>
    where
        Self: 'a;
    fn pending_hint(&self, index: usize, local: &Reception) -> Result<bool, Failure> {
        self.pending_hint(index, local)
    }
    fn receiver<'a>(
        &'a mut self,
        destination: Self::Destination,
        local: &'a Reception,
    ) -> Result<Self::Receiver<'a>, Failure> {
        self.receiver(destination, local)
    }
    fn pause_reception(&mut self, index: usize, local: &mut Reception) -> Result<(), Failure> {
        self.pause_reception(index, local)
    }
    unsafe fn resume_reception(
        &mut self,
        index: usize,
        local: &mut Reception,
    ) -> Result<(), Failure> {
        unsafe { self.resume_reception(index, local) }
    }
}
unsafe impl UserReceiver for Receiver<'_, '_, '_, '_> {
    fn user_window_pending(&self) -> Result<bool, Failure> {
        self.user_window_pending()
    }
    fn expected<'a>(claim: &Self::Claim<'a>) -> bool
    where
        Self: 'a,
    {
        claim.expected()
    }
}
