use limen_treaty::{
    control::{DecodeError, FORGET, RECALL, REQUEST, decode},
    routing::{Error, Form, Identify, Kind, Request, Selector},
};

#[test]
fn selector_preserves_disjoint_abi_and_transport_forms() {
    assert_eq!(Selector::decode(0x8003_0100_0000_0000), Err(Error::Unknown));
    assert_eq!(Selector::decode(0x8004_0000_0000_0000), Err(Error::Unknown));
    assert_eq!(Selector::decode(REQUEST | 1), Err(Error::Invalid));
    assert_eq!(Selector::decode(FORGET | (1 << 32)), Err(Error::Invalid));
    let selector = Selector::decode(REQUEST | (1 << 32)).unwrap();
    assert_eq!(
        (selector.kind(), selector.form()),
        (Kind::Request, Form::Buffer)
    );
    assert_eq!(
        decode(REQUEST | (1 << 32), [1, 4, 0, 0, 0, 0]),
        Err(DecodeError::Routed)
    );
    assert_eq!(
        decode(REQUEST | (1 << 32), [0, 4, 0, 0, 0, 0]),
        Err(DecodeError::Invalid)
    );
}

#[test]
fn malformed_replay_body_does_not_prevent_prefix_classification() {
    let register = Selector::decode(REQUEST).unwrap();
    let old = Request::capture(register, [4, 5, 0, 0, 0, 0]).unwrap();
    let (destination, seq) = old.identity();
    assert_eq!((destination.word(), seq.get()), (4, 5));
    assert_eq!(old.register(), Err(Error::Invalid));
    assert!(Request::capture(register, [4, 0, 1, 0, 0, 0]).is_err());
    let request = Request::capture(register, [4, 5, 9, 1, 2, 3]).unwrap();
    let (op, args) = request.register().unwrap();
    assert_eq!((op.get(), args), (9, [1, 2, 3]));
}

#[test]
fn buffer_checks_alignment_overflow_overlap_and_optional_output() {
    let buffer = Selector::decode(REQUEST | (1 << 32)).unwrap();
    let request = Request::capture(buffer, [1, 1, 0x1000, 16, 0x1010, 8]).unwrap();
    let spans = request.buffers().unwrap();
    assert_eq!(spans.input.range(), 0x1000..0x1010);
    assert_eq!(spans.output.unwrap().range(), 0x1010..0x1018);
    assert_eq!(
        Request::capture(buffer, [1, 1, 0x1000, 16, 0, 0])
            .unwrap()
            .buffers()
            .unwrap()
            .output,
        None
    );
    for words in [
        [1, 1, 0x1001, 16, 0, 0],
        [1, 1, 0x1000, 8, 0, 0],
        [1, 1, 0x1000, 16, 0, 8],
        [1, 1, 0x1000, 16, 0x1008, 8],
        [1, 1, u64::MAX - 7, 16, 0, 0],
    ] {
        let prefix = Request::capture(buffer, words).unwrap();
        assert_eq!(prefix.identity().1.get(), 1);
        assert_eq!(prefix.buffers(), Err(Error::Invalid));
    }
}

#[test]
fn identify_is_a_candidate_for_exact_pair_check_not_a_request() {
    let recall = Selector::decode(RECALL).unwrap();
    let identify = Identify::capture(recall, [4, 0, 2, 5, 7, 1]).unwrap();
    assert_eq!(
        (
            identify.receipt.word(),
            identify.route.word(),
            identify.inspect
        ),
        (4, 5, true)
    );
    assert_eq!(
        Identify::capture(recall, [4, 0, 2, 5, 1, 1]),
        Err(Error::Invalid)
    );
    assert_eq!(
        Identify::capture(recall, [4, 0, 2, 5, 6, 0]),
        Err(Error::Invalid)
    );
    assert_eq!(
        Identify::capture(recall, [4, 1, 2, 5, 7, 0]),
        Err(Error::Invalid)
    );
    assert_eq!(
        Identify::capture(recall, [0, 0, 2, 5, 7, 0]),
        Err(Error::Invalid)
    );
}

#[test]
fn inspect_route_has_exact_ordinary_resolved_header_and_result() {
    use core::num::NonZeroU64;
    use limen_treaty::{
        routing::{InspectRoute, InspectedRoute},
        start::RouteClass,
    };
    assert!(InspectRoute::capture(&[65283, 0]).is_ok());
    for invalid in [
        &[65282, 0][..],
        &[65283, 1],
        &[65283, 2],
        &[65283, 4],
        &[65283, 0, 0],
        &[65283],
    ] {
        assert!(matches!(
            InspectRoute::capture(invalid),
            Err(Error::Invalid)
        ));
    }
    let route = InspectedRoute {
        identity: [0x1234, 0x5678],
        contract: NonZeroU64::new(15).unwrap(),
        major: 5,
        minor: 17,
        class: RouteClass::Control,
    };
    assert_eq!(route.words(), [0x1234, 0x5678, 15, 0x0005_0011, 2]);
    assert_eq!(InspectRoute::OUTPUT_BYTES, 40);
}

#[test]
fn receipt_capture_keeps_sequence_classification_with_the_authorized_route() {
    use limen_treaty::routing::{Receipt, ReceiptOperation};
    let recall = Selector::register(Kind::Recall);
    for (selector, mode, expected) in [
        (recall, 0, ReceiptOperation::Poll),
        (Selector::BUFFER_RECALL, 1, ReceiptOperation::Wait),
        (
            Selector::register(Kind::Forget),
            0,
            ReceiptOperation::Forget,
        ),
    ] {
        let Receipt::Access(access) = Receipt::capture(selector, [5, 0, mode, 0, 0, 0]).unwrap()
        else {
            panic!("history access")
        };
        assert_eq!(access.receipt.word(), 5);
        assert_eq!(access.sequence, 0);
        assert_eq!(access.operation, expected);
        assert_eq!(access.form, selector.form());
        assert_eq!(access.output, None);
    }
    let Receipt::Access(access) =
        Receipt::capture(Selector::BUFFER_RECALL, [5, 6, 0, 0x1000, 16, 0]).unwrap()
    else {
        panic!("buffer poll")
    };
    assert_eq!(access.output.unwrap().range(), 0x1000..0x1010);
    let pair = [5, 0, 2, 6, 7, 1];
    assert_eq!(
        Receipt::capture(recall, pair),
        Identify::capture(recall, pair).map(Receipt::Identify)
    );
}

#[test]
fn malformed_receipt_forms_are_rejected_before_lookup() {
    use limen_treaty::routing::Receipt;
    let recall = Selector::register(Kind::Recall);
    let forget = Selector::register(Kind::Forget);
    for (selector, words) in [
        (Selector::register(Kind::Request), [5, 1, 0, 0, 0, 0]),
        (recall, [0, 1, 0, 0, 0, 0]),
        (recall, [5, 1, 3, 0, 0, 0]),
        (recall, [5, 1, 1, 0x1000, 16, 0]),
        (Selector::BUFFER_RECALL, [5, 0, 2, 6, 7, 1]),
        (Selector::BUFFER_RECALL, [5, 1, 1, 0x1001, 16, 0]),
        (Selector::BUFFER_RECALL, [5, 1, 0, 0x1000, 16, 1]),
        (forget, [5, 1, 1, 0, 0, 0]),
        (forget, [5, 1, 0, 0, 8, 0]),
    ] {
        assert_eq!(Receipt::capture(selector, words), Err(Error::Invalid));
    }
}
