use super::{FundedWaitOutcome, FundedWaitReply};
use core::sync::atomic::AtomicU8;

#[test]
fn funded_wait_reply_retains_the_exact_outcome_once() {
    let reply = FundedWaitReply(AtomicU8::new(0));
    assert_eq!(reply.take(), None);
    for outcome in [
        FundedWaitOutcome::Accepted,
        FundedWaitOutcome::Capacity,
        FundedWaitOutcome::IdentityExhausted,
    ] {
        reply.publish(outcome);
        assert_eq!(reply.take(), Some(outcome));
        assert_eq!(reply.take(), None);
    }
}
