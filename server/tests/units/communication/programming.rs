//! Every call of a native issue method counts as another write.
use super::*;
use metal::interrupt::treaty::{RouteControl, RouteOperation, RouteState};

struct Lease {
    state: RouteState,
    context: u64,
    writes: [usize; 2],
    confirms: usize,
    accepted: bool,
    lose_return: bool,
    retirements: usize,
}

impl Lease {
    fn new() -> Self {
        Self {
            state: RouteState::Prepared,
            context: 2,
            writes: [0; 2],
            confirms: 0,
            accepted: false,
            lose_return: false,
            retirements: 0,
        }
    }

    fn issue(&mut self, operation: RouteOperation) -> Result<(), ()> {
        self.writes[usize::from(operation == RouteOperation::Resume)] += 1;
        self.state = RouteState::Unconfirmed(operation);
        if self.accepted {
            self.state = RouteState::Open;
        }
        if self.lose_return {
            panic!("lost issuer handback");
        }
        Err(())
    }
}

// The original lease retains all effects, including across lost returns.
unsafe impl RouteControl for Lease {
    type Failure = ();
    type Retired = ();

    fn state(&self) -> RouteState {
        self.state
    }

    fn destination(&self) -> Option<(PhysicalAddress, u64, u32)> {
        (self.state != RouteState::Retired).then_some((PhysicalAddress::new(123), self.context, 10))
    }

    unsafe fn publish(&mut self) -> Result<(), ()> {
        self.issue(RouteOperation::Publish)
    }

    unsafe fn resume(&mut self) -> Result<(), ()> {
        self.issue(RouteOperation::Resume)
    }

    fn confirm_enable(&mut self, operation: RouteOperation) -> Result<(), ()> {
        assert_eq!(self.state, RouteState::Unconfirmed(operation));
        self.confirms += 1;
        if !self.accepted {
            return Err(());
        }
        self.state = RouteState::Open;
        Ok(())
    }

    fn mask(&mut self) -> Result<(), ()> {
        self.state = RouteState::Masked;
        Ok(())
    }

    unsafe fn retire(&mut self) -> Result<(), ()> {
        match self.state {
            RouteState::Masked
            | RouteState::Unconfirmed(RouteOperation::Publish | RouteOperation::Resume) => {
                self.retirements += 1;
                self.state = RouteState::Unconfirmed(RouteOperation::Retire);
                Err(())
            }
            RouteState::Unconfirmed(RouteOperation::Retire) => {
                self.state = RouteState::Retired;
                Ok(())
            }
            _ => panic!("retirement must resume the original route exactly once"),
        }
    }
}

#[test]
fn uncertain_enable_is_recovered_once_and_close_cancels_only_unissued_work() {
    local::supply::<32>();
    for early in [true, false] {
        let f = Fixture::new(123);
        let id = f.bind().unwrap();
        let irq = f.irq;
        let mut lease = Lease::new();
        let control = (f.cage(), f.control);
        irq.attach(id, &lease).unwrap();
        assert_eq!(irq.attach(id, &lease), Err(Error::Occupied));
        assert_eq!(irq.rearm(control, id, 1, Slow), Err(Error::Pending));
        let first = irq.rearm(control, id, 0, Slow).unwrap();
        assert_eq!(irq.rearm(control, id, 0, Slow), Err(Error::Pending));
        lease.state = RouteState::Open;
        assert_eq!(unsafe { irq.drive(first, &mut lease) }, Err(Error::Pending));
        assert_eq!(irq.inspect_programming(first), Ok(Progress::Recorded));
        lease.state = RouteState::Prepared;
        for _ in 0..3 {
            assert_eq!(
                unsafe { irq.drive(first, &mut lease) },
                Ok(Progress::Awaiting)
            );
        }
        assert_eq!(lease.writes, [1, 0]);
        assert_eq!(lease.confirms, 2);
        if early {
            irq.unbind(control, id, Slow).unwrap();
            assert_eq!(irq.finalize(id, Slow), Err(Error::Pending));
        }
        lease.accepted = true;
        for _ in 0..2 {
            assert_eq!(
                unsafe { irq.drive(first, &mut lease) },
                Ok(Progress::Completed)
            );
        }
        assert_eq!(lease.confirms, 3);
        lease.mask().unwrap();
        if !early {
            unsafe { irq.cleared(first, &lease) }.unwrap();
            let next = irq.rearm(control, id, 1, Slow).unwrap();
            irq.unbind(control, id, Slow).unwrap();
            assert_eq!(
                unsafe { irq.drive(next, &mut lease) },
                Ok(Progress::Cancelled)
            );
        }
        assert_eq!(lease.writes, [1, 0]);
        assert_eq!(irq.finalize(id, Slow), Err(Error::Pending));
        assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
        assert_eq!(
            lease.state(),
            RouteState::Unconfirmed(RouteOperation::Retire)
        );
        assert_eq!(irq.finalize(id, Slow), Err(Error::Pending));
        assert_eq!(irq.inspect_programming(first), Ok(Progress::Completed));
        assert_eq!(f.bind(), Err(Error::Occupied));
        unsafe { irq.isolate(id, &mut lease) }.unwrap();
        assert_eq!(lease.state(), RouteState::Retired);
        unsafe { irq.isolate(id, &mut lease) }.unwrap();
        assert_eq!(lease.retirements, 1);
        assert_eq!(
            unsafe { irq.drive(first, &mut lease) },
            Err(Error::WrongSource)
        );
        assert_eq!(irq.retire_unprogrammed(id, Slow), Err(Error::Pending));
        assert_eq!(irq.inspect(id), Ok(Phase::Shutting));
        irq.finalize(id, Slow).unwrap();
        let replacement = f.bind().unwrap();
        assert_ne!(replacement, id);
        assert_eq!(irq.inspect_programming(first), Ok(Progress::Completed));
        irq.forget_retired(id).unwrap();
        assert_eq!(irq.inspect_programming(first), Err(Error::Stale));
        irq.unbind(control, replacement, Slow).unwrap();
        irq.retire_unprogrammed(replacement, Slow).unwrap();
    }
}

#[test]
fn lost_issuer_needs_explicit_stop_and_ordered_isolation_before_reuse() {
    local::supply::<32>();
    let f = Fixture::new(123);
    let free = f.edges.capacity().unwrap().free;
    let id = f.bind().unwrap();
    let irq = f.irq;
    let mut lease = Lease::new();
    let control = (f.cage(), f.control);
    irq.attach(id, &lease).unwrap();
    let first = irq.rearm(control, id, 0, Slow).unwrap();
    lease.lose_return = true;
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            irq.drive(first, &mut lease)
        }))
        .is_err()
    );
    lease.lose_return = false;
    let cut = f.revoke_raise.revoke().unwrap();
    assert!(irq.advance_revocation(&cut, Slow).unwrap());
    assert_eq!(
        unsafe { irq.drive(first, &mut lease) },
        Ok(Progress::Issuing)
    );
    assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
    assert_eq!(lease.retirements, 0);
    lease.context = 8;
    assert_eq!(
        unsafe { irq.issuer_stopped(first, &mut lease) },
        Err(Error::WrongSource)
    );
    lease.context = 2;
    assert_eq!(
        unsafe { irq.issuer_stopped(first, &mut lease) },
        Ok(Progress::Awaiting)
    );
    assert_eq!(
        unsafe { irq.issuer_stopped(first, &mut lease) },
        Err(Error::Stale)
    );
    assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
    assert_eq!(irq.inspect_programming(first), Ok(Progress::Awaiting));
    assert_eq!(irq.finalize(id, Slow), Err(Error::Pending));
    assert_eq!(f.edges.capacity().unwrap().free, free - 2);
    unsafe { irq.isolate(id, &mut lease) }.unwrap();
    assert_eq!(lease.writes, [1, 0]);
    assert_eq!(lease.retirements, 1);
    assert_eq!(irq.inspect_programming(first), Ok(Progress::Isolated));
    irq.finalize(id, Slow).unwrap();
    assert_eq!(f.edges.capacity().unwrap().free, free);
    assert_eq!(irq.inspect_programming(first), Ok(Progress::Isolated));
    irq.forget_retired(id).unwrap();
}

#[test]
fn failed_resume_cannot_reopen_its_window_or_consume_other_operation_evidence() {
    local::supply::<32>();
    let f = Fixture::new(123);
    let id = f.bind().unwrap();
    let irq = f.irq;
    let mut lease = Lease::new();
    let control = (f.cage(), f.control);
    irq.attach(id, &lease).unwrap();
    let first = irq.rearm(control, id, 0, Slow).unwrap();
    lease.accepted = true;
    assert_eq!(
        unsafe { irq.drive(first, &mut lease) },
        Ok(Progress::Completed)
    );
    lease.mask().unwrap();
    unsafe { irq.cleared(first, &lease) }.unwrap();
    let next = irq.rearm(control, id, 1, Slow).unwrap();
    lease.accepted = false;
    assert_eq!(
        unsafe { irq.drive(next, &mut lease) },
        Ok(Progress::Awaiting)
    );
    assert_eq!(
        unsafe { irq.drive(first, &mut lease) },
        Ok(Progress::Completed)
    );
    assert_eq!(unsafe { irq.cleared(first, &lease) }, Err(Error::Pending));
    for state in [
        RouteState::Masked,
        RouteState::Unconfirmed(RouteOperation::Publish),
    ] {
        lease.state = state;
        assert_eq!(
            unsafe { irq.drive(next, &mut lease) },
            Ok(Progress::Awaiting)
        );
    }
    assert_eq!(lease.confirms, 0);
    lease.state = RouteState::Unconfirmed(RouteOperation::Resume);
    lease.accepted = true;
    assert_eq!(
        unsafe { irq.drive(next, &mut lease) },
        Ok(Progress::Completed)
    );
    assert_eq!(lease.writes, [1, 1]);
    assert_eq!(lease.confirms, 1);
    lease.mask().unwrap();
    assert_eq!(unsafe { irq.cleared(first, &lease) }, Err(Error::Stale));
    irq.unbind(control, id, Slow).unwrap();
    assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
    unsafe { irq.isolate(id, &mut lease) }.unwrap();
    irq.finalize(id, Slow).unwrap();
}

#[test]
fn source_retains_both_claim_and_worker_until_the_original_owners_return() {
    use metal::interrupt::treaty::{ClaimConfirmation, ClaimId, Completion, HardwareClaim};
    struct Claim(ClaimId, bool);

    // The fixture holds the original claim through its single synchronous completion.
    unsafe impl HardwareClaim for Claim {
        type Error = ();
        fn identity(&self) -> ClaimId {
            self.0
        }
        fn confirm(&mut self, evidence: ClaimConfirmation) -> Result<Completion, ()> {
            (self.1 && evidence.id() == self.0)
                .then_some(Completion::Settled)
                .ok_or(())
        }
        unsafe fn finish(&mut self) -> Result<Completion, ()> {
            assert!(!self.1);
            self.1 = true;
            Ok(Completion::Settled)
        }
    }

    local::supply::<32>();
    for hardware_first in [true, false] {
        let f = Fixture::new(123);
        let id = f.bind().unwrap();
        let irq = f.irq;
        let mut lease = Lease::new();
        let control = (f.cage(), f.control);
        irq.attach(id, &lease).unwrap();
        let program = irq.rearm(control, id, 0, Slow).unwrap();
        let mut claim = Claim(ClaimId::new(PhysicalAddress::new(123), 2, 1, 10), false);
        assert_eq!(
            unsafe { irq.drive(program, &mut lease) },
            Ok(Progress::Awaiting)
        );
        assert_eq!(irq.receive(id, &claim, true, Slow), Err(Error::Pending));
        lease.accepted = true;
        assert_eq!(
            unsafe { irq.drive(program, &mut lease) },
            Ok(Progress::Completed)
        );
        irq.receive(id, &claim, true, Slow).unwrap();
        let batch = irq.take(id, Slow).unwrap();
        lease.mask().unwrap();
        irq.unbind(control, id, Slow).unwrap();
        assert_eq!(irq.publish(batch, Slow), Err(Error::Shutting));
        assert_eq!(unsafe { claim.finish() }, Ok(Completion::Settled));
        if hardware_first {
            unsafe { irq.settled(id, claim.identity()) }.unwrap();
        } else {
            irq.recover(batch).unwrap();
        }
        assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
        assert_eq!(lease.retirements, 0);
        assert_eq!(irq.finalize(id, Slow), Err(Error::Pending));
        if hardware_first {
            irq.recover(batch).unwrap();
        } else {
            unsafe { irq.settled(id, claim.identity()) }.unwrap();
        }
        assert_eq!(irq.outstanding(id), Ok(None));
        assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
        assert_eq!(lease.retirements, 1);
        unsafe { irq.isolate(id, &mut lease) }.unwrap();
        irq.finalize(id, Slow).unwrap();
        assert_eq!(irq.inspect_programming(program), Ok(Progress::Completed));
        assert!(!f.lower());
    }
}

#[test]
fn full_programming_history_survives_retirement_and_rebinding() {
    local::supply::<32>();
    let f = Fixture::new(123);
    let irq = f.irq;
    let id = f.bind().unwrap();
    let control = (f.cage(), f.control);
    let mut lease = Lease::new();
    lease.accepted = true;
    irq.attach(id, &lease).unwrap();
    let mut results = Vec::new();
    for round in 0..8 {
        let program = irq.rearm(control, id, round, Slow).unwrap();
        assert_eq!(
            unsafe { irq.drive(program, &mut lease) },
            Ok(Progress::Completed)
        );
        lease.mask().unwrap();
        if let Some(&previous) = results.last() {
            assert_eq!(unsafe { irq.cleared(previous, &lease) }, Err(Error::Stale));
        }
        unsafe { irq.cleared(program, &lease) }.unwrap();
        results.push(program);
    }
    assert_eq!(irq.rearm(control, id, 8, Slow), Err(Error::Exhausted));
    assert_eq!(lease.writes, [1, 7]);
    irq.unbind(control, id, Slow).unwrap();
    assert_eq!(unsafe { irq.isolate(id, &mut lease) }, Err(Error::Pending));
    unsafe { irq.isolate(id, &mut lease) }.unwrap();
    irq.finalize(id, Slow).unwrap();
    let next = f.bind().unwrap();
    assert_ne!(id, next);
    for result in results {
        assert_eq!(irq.inspect_programming(result), Ok(Progress::Completed));
    }
    irq.forget_retired(id).unwrap();
    irq.unbind(control, next, Slow).unwrap();
    irq.retire_unprogrammed(next, Slow).unwrap();
}
