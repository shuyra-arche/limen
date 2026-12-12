use super::*;

struct Words<'a>(&'a [u64]);

impl Input for Words<'_> {
    type Error = RegisterError;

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
