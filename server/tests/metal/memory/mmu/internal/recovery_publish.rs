//! Two independent original requests share the same exact Resident page.
use super::*;
use limen_server::basis::nest::{
    self, ContextPermit, Nest, NestReserve, RecoveryAddress, RecoveryDecision as Decision,
    RecoveryInput,
};

#[inline(never)]
pub(super) fn check(
    nest: &'static Nest,
    owner: &mut LocalNest<'_, '_>,
    pager: pend::HoldingAccess<ContextPermit>,
    reserve: pend::HoldingAccess<NestReserve>,
    source: &flat::RecoveryWindow<'_>,
    flat: &Flat,
    held: HeldAt,
    publication: ContentPublication,
    select: RecoveryHolding,
    bytes: ByteRange,
    address: u64,
    wrong: NonZeroU64,
    load: &impl Fn(u64) -> u64,
) {
    static INPUT: AccessPreparation = AccessPreparation::new();
    static SECOND: AccessPreparation = AccessPreparation::new();
    let domain = range(address, address + 2 * PAGE);
    let page = address + PAGE;
    let span = owner
        .reserve_recoverable_span(domain, reserve, source, Rights::READ_WRITE, Fast)
        .unwrap();
    let terms = RecoveryAddress {
        context: owner.context(),
        span,
        address: InternalAddress::new(page + 8),
        access: Rights::READ,
    };
    let first = nest.request_recovery(terms, pager, Fast).unwrap();
    let second = nest.request_recovery(terms, pager, Fast).unwrap();
    let to_cancel = nest.request_recovery(terms, pager, Fast).unwrap();
    assert_eq!(
        nest.request_recovery(terms, pager, Fast),
        Err(nest::Error::Capacity)
    );
    assert_eq!(
        nest.cancel_recovery(to_cancel, Fast),
        Ok(Decision::Cancelled)
    );
    nest.acknowledge_recovery(to_cancel, Decision::Cancelled)
        .unwrap();
    let retry = nest.retry_recovery(first, Fast).unwrap();
    assert_ne!(retry, first);
    assert_eq!(nest.recovery_decision(first), Err(nest::Error::Gone));
    let prepare = |slot| {
        flat.select_recoverable(
            held,
            publication,
            &select,
            &RECOVERED_CELL,
            bytes,
            cell::AccessRequest::for_context(terms.context, Rights::READ_WRITE),
            slot,
            Fast,
        )
        .unwrap()
    };
    let input = RecoveryInput {
        held,
        publication,
        access: prepare(&INPUT),
    };
    let stale = RecoveryInput {
        publication: ContentPublication {
            version: wrong,
            ..publication
        },
        ..input
    };
    assert!(unsafe { owner.publish_recovery(retry, stale, &INPUT, pager, Fast) }.is_err());
    assert_eq!(nest.recovery_decision(retry), Ok(Decision::Waiting));
    assert_eq!(INPUT.observe(), Ok(Some(input.access)));
    let map = unsafe { owner.publish_recovery(retry, input, &INPUT, pager, Fast) }.unwrap();
    assert_eq!(
        unsafe { owner.publish_recovery(retry, input, &INPUT, pager, Fast) },
        Ok(map)
    );
    assert_eq!(
        unsafe { owner.publish_recovery(retry, stale, &INPUT, pager, Fast) },
        Err(nest::Error::Conflict)
    );
    assert!(!nest.recovery_ready(retry, Fast).unwrap());
    assert_eq!(
        unsafe { owner.advance_projection(map.projection(), Fast) },
        Ok(ProjectionProgress::Active)
    );
    assert!(nest.recovery_ready(retry, Fast).unwrap());
    assert_eq!(load(page + 8), INITIAL_WORD);
    assert_eq!(load(page + PAGE - 8), FAR_WORD);
    let other = RecoveryInput {
        access: prepare(&SECOND),
        ..input
    };
    assert_eq!(
        unsafe { owner.publish_recovery(second, other, &SECOND, pager, Fast) },
        Ok(map)
    );
    assert_eq!(SECOND.observe(), Ok(Some(other.access)));
    assert!(nest.recovery_ready(second, Fast).unwrap());
    static CONSUMER: DirectSlot<ContextPermit> = DirectSlot::new();
    let (consumer, close) = owner
        .derive_context(pager, &CONSUMER, nest::ContextRights::Recover, Fast)
        .unwrap();
    let waiting = nest.request_recovery(terms, consumer, Fast).unwrap();
    owner.retract_recovery(retry, map).unwrap();
    assert!(!nest.recovery_ready(second, Fast).unwrap());
    assert!(unsafe { owner.publish_recovery(waiting, other, &SECOND, pager, Fast) }.is_err());
    assert_eq!(
        unsafe { owner.advance_projection(map.projection(), Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(
        unsafe { owner.publish_recovery(retry, input, &INPUT, pager, Fast) },
        Ok(map)
    );
    assert_eq!(nest.recovery_decision(waiting), Ok(Decision::Waiting));
    let later = unsafe { owner.publish_recovery(waiting, other, &SECOND, pager, Fast) }.unwrap();
    assert_ne!(map, later);
    assert_eq!(
        unsafe { owner.advance_projection(later.projection(), Fast) },
        Ok(ProjectionProgress::Active)
    );
    owner.retract_recovery(retry, map).unwrap();
    assert!(nest.recovery_ready(waiting, Fast).unwrap());
    close.revoke().unwrap();
    assert!(!nest.recovery_ready(waiting, Fast).unwrap());
    assert_eq!(
        nest.recovery_decision(waiting).unwrap(),
        Decision::Published {
            input: other,
            mapping: later
        }
    );
    owner.retract_recovery(waiting, later).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(later.projection(), Fast) },
        Ok(ProjectionProgress::Removed)
    );
    for (attempt, input, mapping) in [
        (retry, input, map),
        (second, other, map),
        (waiting, other, later),
    ] {
        nest.acknowledge_recovery(attempt, Decision::Published { input, mapping })
            .unwrap();
        assert_eq!(nest.recovery_decision(attempt), Err(nest::Error::Gone));
    }
    consumer.release().unwrap();
    owner.begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    write(
        "PASS recovery-publish originals=3 observe=1 retry=1 replay=1 retract=1 ready=1 independent-reuse=1\n",
    );
}
