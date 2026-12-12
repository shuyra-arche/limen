use limen_treaty::{
    control::REQUEST,
    model::Handle,
    routing::{Request, Selector},
    units::{
        RegisterError::{Invalid, Unsupported},
        communication::sign::{self, Cancellation, Outcome, Wait},
        execution::{self, Submit},
    },
};

fn register([operation, subject, first, second]: [u64; 4]) -> Request {
    Request::capture(
        Selector::decode(REQUEST).unwrap(),
        [7, 1, operation, subject, first, second],
    )
    .unwrap()
}

#[test]
fn operation_four_has_two_distinct_route_contracts() {
    assert_eq!((execution::CONTRACT, sign::CONTRACT), (0x1001, 0x1008));
    let handle = Handle::from_word(42).unwrap();
    let submit = Submit(handle);
    let wait = Wait(handle);
    assert_eq!(submit.words(), [4, 42, 0, 0]);
    assert_eq!(wait.words(), submit.words());
    assert_eq!(Submit::capture(&register(submit.words())), Ok(submit));
    assert_eq!(Wait::capture(&register(wait.words())), Ok(wait));
}

#[test]
fn classify_the_operation_and_form_before_the_subject() {
    for (words, error) in [
        ([0, 0, 1, 1], Invalid),
        ([5, 0, 1, 1], Unsupported),
        ([4, 0, 0, 0], Invalid),
    ] {
        let request = register(words);
        assert_eq!(Submit::capture(&request), Err(error));
        assert_eq!(Wait::capture(&request), Err(error));
    }
    for words in [[4, 0, 1, 0], [4, 42, 0, 1]] {
        let request = register(words);
        assert_eq!(Submit::capture(&request), Err(Invalid));
        assert_eq!(Wait::capture(&request), Err(Unsupported));
    }
    let buffer = Request::capture(
        Selector::decode(REQUEST | (1 << 32)).unwrap(),
        [7, 1, 4, 42, 0, 0],
    )
    .unwrap();
    assert_eq!(Submit::capture(&buffer), Err(Invalid));
    assert_eq!(Wait::capture(&buffer), Err(Invalid));
}

#[test]
fn untimed_single_source_wait_checks_the_entire_result() {
    assert_eq!(Outcome::decode([1, 0]), Some(Outcome::Event));
    assert_eq!(Outcome::decode([2, 0]), Some(Outcome::SourceShut));
    for (detail, reason) in [
        (1, Cancellation::Revoked),
        (2, Cancellation::UnitEnded),
        (3, Cancellation::Withdrawn),
        (4, Cancellation::Explicit),
    ] {
        assert_eq!(
            Outcome::decode([4, detail]),
            Some(Outcome::Cancelled(reason))
        );
    }
    for words in [[0, 0], [1, 1], [2, 1], [3, 0], [4, 0], [4, 5], [5, 0]] {
        assert_eq!(Outcome::decode(words), None);
    }
}

#[test]
fn interrupt_registers_and_extended_request_are_disjoint() {
    use limen_treaty::units::communication::interrupt::{self, Operation::*};
    assert_eq!(
        (
            interrupt::CONTRACT,
            interrupt::MAJOR,
            interrupt::REARM_BYTES
        ),
        (0x100b, 2, 48)
    );
    let h = Handle::from_word(42).unwrap();
    let tick = Handle::from_word(43).unwrap();
    for op in [
        Bind(h, tick),
        Unbind(h, [8, 9]),
        InspectBinding(h, [8, 9]),
        InspectProgramming(h, [9, 9]),
    ] {
        assert_eq!(
            interrupt::Operation::capture(&register(op.register().unwrap())),
            Ok(op)
        );
        assert!(op.rearm_words().is_none());
    }
    for round in [0, 1, u64::MAX] {
        let r = Rearm(h, [8, 9], round);
        assert_eq!(r.register(), None);
        assert_eq!(
            interrupt::Operation::capture_rearm(r.rearm_words().unwrap()),
            Ok(r)
        );
    }
    for bad in [[3, 1, 42, 8, 9, 0], [3, 0, 0, 8, 9, 1], [3, 0, 42, 0, 0, 1]] {
        assert_eq!(interrupt::Operation::capture_rearm(bad), Err(Invalid));
    }
    assert_eq!(
        interrupt::Operation::capture_rearm([2, 0, 42, 8, 9, 0]),
        Err(Unsupported)
    );
    assert_eq!(
        interrupt::Operation::capture(&register([3, 42, 8, 9])),
        Err(Unsupported)
    );
    for bad in [[1, 42, 43, 1], [1, 42, 0, 0], [2, 42, 0, 0], [4, 0, 8, 9]] {
        assert_eq!(interrupt::Operation::capture(&register(bad)), Err(Invalid));
    }
}
