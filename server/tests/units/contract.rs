use super::*;

struct Words<'a>(&'a [u64]);

impl Input for Words<'_> {
    type Error = RegisterError;

    fn read_into(self, address: u64, out: &mut [u64]) -> Result<(), Self::Error> {
        assert_eq!(address, 0x1000);
        out.copy_from_slice(self.0);
        Ok(())
    }
    fn read<const N: usize>(self, address: u64) -> Result<[u64; N], Self::Error> {
        assert_eq!(address, 0x1000);
        Ok(self.0.try_into().expect("exact input extent"))
    }
}

fn span(bytes: u64) -> Buffer {
    Buffer::decode(0x1000, bytes).unwrap().unwrap()
}

#[test]
fn only_the_appointed_contract_reads_the_extended_body() {
    let rearm = interrupt::Operation::Rearm(Handle::from_word(5).unwrap(), [2, 4], 7);
    let words = rearm.rearm_words().unwrap();
    let extended = span(core::mem::size_of_val(&words) as u64);
    assert_eq!(
        Contract::Interrupt.capture_buffer(extended, Words(&words)),
        Ok(Operation::Interrupt(rearm))
    );
    for contract in [Contract::Execution, Contract::Sign] {
        assert_eq!(
            contract.capture_buffer(extended, Words(&[])),
            Err(RegisterError::Invalid)
        );
    }
}

#[test]
fn each_route_accepts_only_the_exact_inspection_header() {
    for contract in [Contract::Execution, Contract::Sign, Contract::Interrupt] {
        assert_eq!(
            contract.capture_buffer(span(16), Words(&InspectRoute::INPUT)),
            Ok(Operation::Inspect)
        );
        assert_eq!(
            contract.capture_buffer(span(16), Words(&[0, 0])),
            Err(RegisterError::Invalid)
        );
        assert_eq!(
            contract.capture_buffer(span(16), Words(&[3, 0])),
            Err(RegisterError::Unsupported)
        );
        assert_eq!(
            contract.capture_buffer(span(24), Words(&[])),
            Err(RegisterError::Invalid)
        );
    }
}

#[test]
fn tick_grants_retain_the_same_failure_for_listen_and_raise() {
    use crate::{
        basis::sign::{GrantError, TickError},
        units::request::Rejection,
    };
    assert!(matches!(
        Rejection::from(GrantError::Rights),
        Rejection::Denied
    ));
    assert!(matches!(
        Rejection::from(GrantError::Tick(TickError::Capacity)),
        Rejection::Capacity
    ));
    assert!(matches!(
        Rejection::from(GrantError::Tick(TickError::Shutting)),
        Rejection::Closed
    ));
}

#[test]
fn only_wait_needs_the_original_park_and_the_contract_owns_its_version() {
    let subject = Handle::from_word(13).unwrap();
    assert!(Operation::SignWait(subject).waits_on_caller());
    for operation in [
        Operation::Submit(subject),
        Operation::Inspect,
        Operation::Interrupt(interrupt::Operation::Unbind(subject, [1, 2])),
    ] {
        assert!(!operation.waits_on_caller());
    }
    assert_eq!(Contract::Interrupt.major(), interrupt::MAJOR);
    assert_eq!(Contract::Execution.major(), 1);
    assert_eq!(Contract::Sign.major(), 1);
}

#[test]
fn delivery_capture_is_bounded_and_domain_local() {
    let key = [8, 0, 1, 2, 3, 4, 5];
    assert!(matches!(
        Contract::Cage.capture_buffer(span(56), Words(&key)),
        Ok(Operation::Delivery(_))
    ));
    assert!(
        Contract::Copy
            .capture_buffer(span(56), Words(&key))
            .is_err()
    );
    assert_eq!(
        Contract::Cage.capture_buffer(span(4096), Words(&[])),
        Err(RegisterError::Invalid)
    );
    let reserve = [1, 0, 1, 2, 1, 1, 1, 10, 11, 3, 0x501, 1, 7];
    assert!(matches!(
        Contract::Cage.capture_buffer(span(104), Words(&reserve)),
        Ok(Operation::Delivery(_))
    ));
}
