//! Separate consumer of the two public crates. Inspect every call before
//! supplying a scripted return. No Server or machine state is synthesized.

#![no_std]

use core::num::NonZeroU64;
use limen_client::{
    Decision, Error, Mode, Observer,
    transport::{Frame, Transport},
    units::{communication::sign::Sign, execution::Execution},
};
use limen_treaty::{
    control::{FORGET, RECALL, REQUEST},
    model::Handle,
    reply::{Guarantee, Phase, Transport as Status},
    routing::{Identify, InspectRoute, Request, Selector},
    start::{RouteClass, RouteDescription},
    units::{
        communication::sign::{self, Cancellation, Outcome},
        execution,
    },
};

const DONE: u64 = 4 << 16;
const FORGOTTEN: [u64; 3] = [6 << 16, 0, 0];
const FULL: [u64; 6] = [8, 0, 2, 7, 7, 1];
const STATUS: [u64; 6] = [8, 0, 2, 7, 1, 0];
const ID: [u64; 3] = [0, 21, 34];

fn route(contract: u64) -> RouteDescription {
    RouteDescription {
        contract,
        major: 1,
        minor: 0,
        class: RouteClass::Business,
        identity: [21, 34],
        route: 7,
        receipt: 8,
    }
}
fn description(contract: u64) -> [u64; 5] {
    [21, 34, contract, 1 << 16, 1]
}
fn one() -> NonZeroU64 {
    NonZeroU64::MIN
}
fn subject() -> Handle {
    Handle::from_word(17).unwrap()
}

enum Step {
    Delivery([u64; 7], [u64; 3]),
    Register(u64, [u64; 6], [u64; 3]),
    Inspect(u64, [u64; 5], [u64; 3]),
    Recover(u64, [u64; 5], [u64; 3]),
}
use Step::*;

struct Peer<'a>(&'a [Step]);

impl Transport for Peer<'_> {
    fn invoke(&mut self, mut frame: Frame<'_>) -> [u64; 3] {
        let (step, tail) = self.0.split_first().expect("unexpected call");
        self.0 = tail;
        let selector = frame.selector();
        let words = frame.words();
        assert_eq!(Selector::decode(selector.word()), Ok(selector));
        let (output, reply) = match *step {
            Delivery(input, reply) => {
                assert_eq!(selector, Selector::BUFFER_REQUEST);
                assert_eq!(words[1], 2);
                assert_eq!(frame.input(), input.map(u64::to_le));
                return reply;
            }
            Register(op, expected, reply) => {
                assert_eq!((selector.word(), words), (op, expected));
                assert!(frame.input().is_empty() && frame.output().is_empty());
                if op == RECALL && words[1] == 0 {
                    let id = Identify::capture(selector, words).unwrap();
                    assert_eq!(id.words(), words);
                }
                return reply;
            }
            Inspect(seq, output, reply) => {
                assert_eq!(selector.word(), REQUEST | 1 << 32);
                let request = Request::capture(selector, words).unwrap();
                let buffers = request.buffers().unwrap();
                assert_eq!(request.identity().0.word(), 7);
                assert_eq!(request.identity().1.get(), seq);
                assert_eq!(buffers.input.range().start, frame.input().as_ptr() as u64);
                assert_eq!(
                    buffers.output.unwrap().range().start,
                    frame.output().as_mut_ptr() as u64
                );
                assert_eq!((words[3], words[5]), (16, 40));
                assert_eq!(frame.input(), InspectRoute::INPUT.map(u64::to_le));
                (output, reply)
            }
            Recover(seq, output, reply) => {
                assert_eq!(selector.word(), RECALL | 1 << 32);
                assert!(frame.input().is_empty());
                assert_eq!(
                    words,
                    [8, seq, 0, frame.output().as_mut_ptr() as u64, 40, 0]
                );
                (output, reply)
            }
        };
        frame.output().copy_from_slice(&output.map(u64::to_le));
        reply
    }
}

fn close(seq: u64) -> Step {
    Register(FORGET, [8, seq, 0, 0, 0, 0], FORGOTTEN)
}

#[test]
fn submit_retains_one_original_decision_through_replay_and_close() {
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, description(execution::CONTRACT), [DONE, 40, 0]),
        close(1),
        Register(REQUEST, [7, 2, 4, 17, 0, 0], [8, 0, 0]),
        Register(RECALL, [8, 2, 0, 0, 0, 0], [1 << 16, 0, 0]),
        Register(RECALL, [8, 2, 1, 0, 0, 0], [DONE, 0, 0]),
        Register(FORGET, [8, 2, 0, 0, 0, 0], [5, 0, 0]),
        close(2),
        Register(REQUEST, [7, 3, 4, 17, 0, 0], [3 << 16, 2, 0]),
        close(3),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    client.open().unwrap();
    assert!(
        matches!(client.submit(subject()),Err(Error::Transport{tag,..}) if tag.transport==Status::AlreadyPublished)
    );
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    assert_eq!(
        client.recall(Mode::Poll).unwrap().decision,
        Decision::Received
    );
    assert_eq!(client.forget(), Err(Error::WrongState));
    assert_eq!(
        client.recall(Mode::Wait).unwrap().decision,
        Decision::Done(())
    );
    assert!(client.forget().is_err());
    assert_eq!(client.sequence().unwrap().get(), 2);
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    client.forget().unwrap();
    assert_eq!(
        client.submit(subject()).unwrap().decision,
        Decision::Rejected(2)
    );
    client.forget().unwrap();
    assert!(peer.0.is_empty());
}

#[test]
fn sign_recall_decodes_the_original_outcome_after_interruption() {
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, description(sign::CONTRACT), [DONE, 40, 0]),
        close(1),
        Register(REQUEST, [7, 2, 4, 17, 0, 0], [13, 0, 0]),
        Register(RECALL, [8, 2, 1, 0, 0, 0], [DONE, 4, 3]),
        close(2),
        Register(REQUEST, [7, 3, 4, 17, 0, 0], [DONE, 1, 0]),
    ]);
    let mut client = Sign::new(&mut peer, route(sign::CONTRACT), one());
    client.open().unwrap();
    assert!(
        matches!(client.wait(subject()),Err(Error::Transport{tag,..}) if tag.transport==Status::Interrupted)
    );
    assert_eq!(
        client.recall(Mode::Wait).unwrap().decision,
        Decision::Done(Outcome::Cancelled(Cancellation::Withdrawn))
    );
    client.forget().unwrap();
    assert_eq!(
        client.wait(subject()).unwrap().decision,
        Decision::Done(Outcome::Event)
    );
    assert!(peer.0.is_empty());
}

#[test]
fn only_a_complete_inspection_can_open_a_route() {
    let exact = description(execution::CONTRACT);
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, exact, [DONE | 11, 40, 0]),
        Recover(1, exact, [DONE | 10, 0, 0]),
        Recover(1, exact, [DONE, 32, 0]),
        Recover(1, exact, [DONE, 40, 0]),
        Register(FORGET, [8, 1, 0, 0, 0, 0], [5, 0, 0]),
        close(1),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
    assert!(
        matches!(client.open(),Err(Error::Transport{tag,required:Some(40)}) if tag.phase==Phase::Done && tag.transport==Status::OutputSize)
    );
    assert!(
        matches!(client.open(),Err(Error::Transport{tag,..}) if tag.phase==Phase::Done && tag.transport==Status::Address)
    );
    assert_eq!(client.open(), Err(Error::Malformed));
    assert!(client.open().is_err());
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    client.open().unwrap();
    assert!(peer.0.is_empty());
}

#[test]
fn mismatch_closes_inspection_and_never_publishes_business_work() {
    for field in 0..5 {
        let mut body = description(sign::CONTRACT);
        body[field] += 1;
        let mut peer = Peer(&[
            Register(RECALL, FULL, ID),
            Inspect(1, body, [DONE, 40, 0]),
            close(1),
        ]);
        let mut client = Sign::new(&mut peer, route(sign::CONTRACT), one());
        assert_eq!(client.open(), Err(Error::WrongRoute));
        assert_eq!(client.open(), Err(Error::WrongRoute));
        assert_eq!(client.wait(subject()), Err(Error::WrongState));
        assert!(peer.0.is_empty());
    }
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, [2, 0, 0, 0, 0], [3 << 16, 16, 0]),
        close(1),
    ]);
    assert_eq!(
        Sign::new(&mut peer, route(sign::CONTRACT), one()).open(),
        Err(Error::InspectionRejected(2))
    );
    assert!(peer.0.is_empty());
}

#[test]
fn no_slot_is_used_for_wrong_contract_failed_identify_or_status_only() {
    assert_eq!(
        Sign::new(Peer(&[]), route(execution::CONTRACT), one()).open(),
        Err(Error::WrongRoute)
    );
    for reply in [[3, 0, 0], [12, 0, 0], [0, 21, 35]] {
        let mut peer = Peer(&[Register(RECALL, FULL, reply)]);
        assert!(
            Execution::new(&mut peer, route(execution::CONTRACT), one())
                .open()
                .is_err()
        );
        assert!(peer.0.is_empty());
    }
    let mut peer = Peer(&[
        Register(RECALL, STATUS, ID),
        Register(RECALL, [8, 1, 0, 0, 0, 0], [UNPUBLISHED, 0, 0]),
        Register(RECALL, [8, 1, 0, 0, 0, 0], [2 << 16, 0, 0]),
        Register(RECALL, [8, 1, 1, 0, 0, 0], [DONE | 3 << 24, 0, 0]),
        Register(RECALL, [8, 1, 0, 0, 0, 0], [DONE, 1, 0]),
        Register(RECALL, [8, 1, 0, 0, 0, 0], [DONE | 11, 40, 0]),
    ]);
    let mut observer = Observer::new(&mut peer, route(sign::CONTRACT)).unwrap();
    assert_eq!(
        observer.recall(one(), Mode::Poll).unwrap().phase,
        Phase::Unpublished
    );
    assert_eq!(
        observer.recall(one(), Mode::Poll).unwrap().phase,
        Phase::Admitted
    );
    let tag = observer.recall(one(), Mode::Wait).unwrap();
    assert_eq!((tag.phase, tag.guarantee), (Phase::Done, Guarantee::Lost));
    for _ in 0..2 {
        assert_eq!(observer.recall(one(), Mode::Poll), Err(Error::Malformed));
    }
    assert!(peer.0.is_empty());
}

#[test]
fn independent_status_receipt_needs_no_route_and_rechecks_each_use() {
    let mut peer = Peer(&[
        Register(RECALL, [17, 1, 0, 0, 0, 0], [1 << 16, 0, 0]),
        Register(RECALL, [17, 1, 1, 0, 0, 0], [Status::Denied as u64, 0, 0]),
        Register(RECALL, [17, 1, 0, 0, 0, 0], [Status::Stale as u64, 0, 0]),
        Register(RECALL, [17, 1, 0, 0, 0, 0], [DONE, 1, 0]),
    ]);
    let mut observer = Observer::from_receipt(&mut peer, subject());
    assert_eq!(
        observer.recall(one(), Mode::Poll).unwrap().phase,
        Phase::Received
    );
    for (mode, expected) in [(Mode::Wait, Status::Denied), (Mode::Poll, Status::Stale)] {
        assert!(matches!(observer.recall(one(), mode),
            Err(Error::Transport { tag, required: None }) if tag.transport == expected));
    }
    assert_eq!(observer.recall(one(), Mode::Poll), Err(Error::Malformed));
    assert!(peer.0.is_empty());
}

#[test]
fn sequence_never_wraps_after_the_last_result() {
    let last = u64::MAX;
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(last - 1, description(execution::CONTRACT), [DONE, 40, 0]),
        close(last - 1),
        Register(REQUEST, [7, last, 4, 17, 0, 0], [DONE, 0, 0]),
        close(last),
    ]);
    let mut client = Execution::new(
        &mut peer,
        route(execution::CONTRACT),
        NonZeroU64::new(last - 1).unwrap(),
    );
    client.open().unwrap();
    client.submit(subject()).unwrap();
    client.forget().unwrap();
    assert_eq!(client.sequence(), None);
    assert_eq!(client.submit(subject()), Err(Error::Exhausted));
    assert!(peer.0.is_empty());
}

const UNPUBLISHED: u64 = 7 << 16;
const SUBMIT: [u64; 6] = [7, 2, 4, 17, 0, 0];
const RECEIPT_TWO: [u64; 6] = [8, 2, 0, 0, 0, 0];

#[test]
fn publication_evidence_alone_releases_the_attempt() {
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, description(execution::CONTRACT), [DONE, 40, 0]),
        close(1),
        Register(REQUEST, SUBMIT, [UNPUBLISHED | 5, 0, 0]),
        Register(REQUEST, SUBMIT, [5, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [9, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [UNPUBLISHED, 1, 0]),
        Register(RECALL, [8, 2, 1, 0, 0, 0], [UNPUBLISHED, 0, 0]),
        Register(REQUEST, SUBMIT, [3 << 16, 12, 0]),
        close(2),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
    client.open().unwrap();
    assert!(
        matches!(client.submit(subject()), Err(Error::Transport { tag, .. }) if tag.phase == Phase::Unpublished && tag.transport == Status::Busy)
    );
    assert_eq!(client.recall(Mode::Poll), Err(Error::WrongState));
    assert!(
        matches!(client.submit(subject()), Err(Error::Transport { tag, .. }) if tag.phase == Phase::Unobserved)
    );
    assert!(
        matches!(client.recall(Mode::Poll), Err(Error::Transport { tag, .. }) if tag.transport == Status::InvalidSequence)
    );
    assert_eq!(client.recall(Mode::Poll), Err(Error::Malformed));
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    assert_eq!(client.recall(Mode::Wait), Err(Error::Unpublished));
    assert_eq!(client.sequence().unwrap().get(), 2);
    assert_eq!(
        client.submit(subject()).unwrap().decision,
        Decision::Rejected(12)
    );
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    client.forget().unwrap();
    assert!(peer.0.is_empty());
}

#[test]
fn lost_publication_and_close_recover_on_the_original_sequence() {
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, description(execution::CONTRACT), [DONE, 40, 0]),
        close(1),
        Register(REQUEST, SUBMIT, [1 << 63, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [1 << 16, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [UNPUBLISHED, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [DONE, 0, 0]),
        Register(FORGET, RECEIPT_TWO, [6 << 16, 1, 0]),
        Register(FORGET, RECEIPT_TWO, [7, 0, 1]),
        Register(FORGET, RECEIPT_TWO, [7 | (1 << 24), 0, 0]),
        Register(FORGET, RECEIPT_TWO, [7 | DONE, 0, 0]),
        Register(FORGET, RECEIPT_TWO, [3, 0, 0]),
        Register(FORGET, RECEIPT_TWO, [7, 0, 0]),
        Register(REQUEST, [7, 3, 4, 17, 0, 0], [DONE, 0, 0]),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
    client.open().unwrap();
    assert_eq!(client.submit(subject()), Err(Error::Malformed));
    assert_eq!(client.forget(), Err(Error::WrongState));
    assert_eq!(
        client.recall(Mode::Poll).unwrap().decision,
        Decision::Received
    );
    assert_eq!(client.recall(Mode::Poll), Err(Error::Malformed));
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    assert_eq!(
        client.recall(Mode::Poll).unwrap().decision,
        Decision::Done(())
    );
    for _ in 0..4 {
        assert_eq!(client.forget(), Err(Error::Malformed));
        assert_eq!(client.recall(Mode::Poll), Err(Error::WrongState));
        assert_eq!(client.submit(subject()), Err(Error::WrongState));
        assert_eq!(client.sequence().unwrap().get(), 2);
    }
    assert!(
        matches!(client.forget(), Err(Error::Transport { tag, .. }) if tag.transport == Status::Denied)
    );
    client.forget().unwrap();
    assert_eq!(client.forget(), Err(Error::WrongState));
    assert_eq!(
        client.submit(subject()).unwrap().decision,
        Decision::Done(())
    );
    assert!(peer.0.is_empty());
}

#[test]
fn inspection_retries_only_after_proof_and_preserves_refusal_across_close() {
    let exact = description(execution::CONTRACT);
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, exact, [UNPUBLISHED | 10, 0, 0]),
        Register(RECALL, FULL, ID),
        Inspect(1, exact, [10, 0, 0]),
        Recover(1, exact, [UNPUBLISHED, 0, 0]),
        Register(RECALL, FULL, ID),
        Inspect(1, [12, 0, 0, 0, 0], [3 << 16, 16, 0]),
        Register(FORGET, [8, 1, 0, 0, 0, 0], [1 << 32, 0, 0]),
        Register(FORGET, [8, 1, 0, 0, 0, 0], [7, 0, 0]),
        Register(RECALL, FULL, ID),
        Inspect(2, exact, [DONE | 10, 0, 0]),
        Recover(2, exact, [UNPUBLISHED, 0, 0]),
        Recover(2, exact, [DONE, 40, 0]),
        close(2),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
    assert!(
        matches!(client.open(), Err(Error::Transport{tag,..}) if tag.phase == Phase::Unpublished)
    );
    assert!(
        matches!(client.open(), Err(Error::Transport{tag,..}) if tag.phase == Phase::Unobserved)
    );
    assert_eq!(client.open(), Err(Error::Unpublished));
    assert_eq!(client.open(), Err(Error::Malformed));
    assert_eq!(client.open(), Err(Error::InspectionRejected(12)));
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    assert!(matches!(client.open(), Err(Error::Transport{tag,..}) if tag.phase == Phase::Done));
    assert_eq!(client.open(), Err(Error::Malformed));
    client.open().unwrap();
    assert_eq!(client.sequence().unwrap().get(), 3);
    assert!(peer.0.is_empty());
}

#[test]
fn expired_close_at_the_last_sequence_never_wraps() {
    let last = u64::MAX;
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(last, description(execution::CONTRACT), [DONE, 40, 0]),
        Register(FORGET, [8, last, 0, 0, 0, 0], [0, 0, 0]),
        Register(FORGET, [8, last, 0, 0, 0, 0], [7, 0, 0]),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), NonZeroU64::MAX);
    assert_eq!(client.open(), Err(Error::Malformed));
    assert_eq!(client.open(), Err(Error::Exhausted));
    assert_eq!(client.sequence(), None);
    assert!(peer.0.is_empty());
}

#[test]
fn malformed_request_cannot_release_a_sequence_or_invent_a_publication() {
    for bad in [
        [UNPUBLISHED, 0, 0],
        [UNPUBLISHED | 5, 0, 1],
        [UNPUBLISHED | 5 | (1 << 24), 0, 0],
        [UNPUBLISHED | 13, 0, 0],
        [DONE | 2, 0, 0],
        [DONE, 0, 1],
        [8, 1, 0],
    ] {
        let mut peer = Peer(&[
            Register(RECALL, FULL, ID),
            Inspect(1, description(execution::CONTRACT), [DONE, 40, 0]),
            close(1),
            Register(REQUEST, SUBMIT, bad),
            Register(RECALL, RECEIPT_TWO, [UNPUBLISHED, 0, 0]),
            Register(REQUEST, SUBMIT, [DONE, 0, 0]),
        ]);
        let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
        client.open().unwrap();
        assert_eq!(client.submit(subject()), Err(Error::Malformed));
        assert_eq!(client.submit(subject()), Err(Error::WrongState));
        assert_eq!(client.recall(Mode::Poll), Err(Error::Unpublished));
        assert_eq!(
            client.submit(subject()).unwrap().decision,
            Decision::Done(())
        );
        assert!(peer.0.is_empty());
    }
}

#[test]
fn expired_observation_cannot_acknowledge_an_unread_result() {
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, description(execution::CONTRACT), [DONE, 40, 0]),
        close(1),
        Register(REQUEST, SUBMIT, [5, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [7, 0, 0]),
        Register(RECALL, RECEIPT_TWO, [UNPUBLISHED, 0, 0]),
    ]);
    let mut client = Execution::new(&mut peer, route(execution::CONTRACT), one());
    client.open().unwrap();
    assert!(client.submit(subject()).is_err());
    assert!(
        matches!(client.recall(Mode::Poll), Err(Error::Transport { tag, .. }) if tag.transport == Status::Expired)
    );
    assert_eq!(client.recall(Mode::Poll), Err(Error::Malformed));
    assert_eq!(client.forget(), Err(Error::WrongState));
    assert_eq!(client.submit(subject()), Err(Error::WrongState));
    assert_eq!(client.sequence().unwrap().get(), 2);
    assert!(peer.0.is_empty());
}

#[test]
fn delivery_recall_recovers_the_nested_result_without_a_second_delivery() {
    use limen_client::units::delivery::CopyService;
    use limen_treaty::units::delivery::{COPY, Disposition};
    let input = [6, 0, 3, 17, 8, 42, 9];
    let mut peer = Peer(&[
        Register(RECALL, FULL, ID),
        Inspect(1, description(COPY), [DONE, 40, 0]),
        close(1),
        Delivery(input, [DONE | 10, 0, 0]),
        Recover(2, [3, 16, 65538, 0, 0], [DONE, 32, 0]),
        close(2),
    ]);
    let mut c = CopyService::new(&mut peer, route(COPY), one());
    c.open().unwrap();
    let mut output = [0; 5];
    assert!(c.request(&input, &mut output).is_err());
    assert_eq!(c.request(&input, &mut output), Err(Error::WrongState));
    assert_eq!(c.key().unwrap().sequence, 2);
    assert_eq!(c.recall(&mut output).unwrap().decision, Decision::Done(4));
    assert_eq!(
        Disposition::decode(COPY, &output[..4]),
        Ok(Disposition::Failed(65538))
    );
    c.forget().unwrap();
    assert!(peer.0.is_empty())
}
