//! Two independent original requests share the same exact Resident page.
use super::*;
use limen_server::basis::nest::{
    self, ContextPermit, Nest, NestReserve, RecoveryAddress, RecoveryDecision as Decision,
    RecoveryInput, delivery,
};
use limen_server::cross::mapping::internal::Custody;

#[inline(never)]
pub(super) fn check(
    nest: &'static Nest,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<ContextPermit>,
    #[cfg(target_arch = "riscv64")] peer: (nest::ContextId, pend::HoldingAccess<ContextPermit>),
    reserve: pend::HoldingAccess<NestReserve>,
    source: &flat::RecoveryWindow<'_>,
    flat: &Flat,
    held: HeldAt,
    publication: ContentPublication,
    grants: NativeGrants,
    select: RecoveryHolding,
    bytes: ByteRange,
    address: u64,
    wrong: NonZeroU64,
    load: &impl Fn(u64) -> u64,
    context_supply: &'static PendPool<ContextPermit>,
    delivery_supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
) {
    let domain = range(address, address + 2 * PAGE);
    let page = address + PAGE;
    #[cfg(target_arch = "riscv64")]
    let previous = {
        let previous = owner.reserve_span(domain.into()).unwrap();
        owner.nest().begin_release_span(previous).unwrap();
        owner.finish_release_span(previous).unwrap();
        previous
    };
    let span = owner
        .reserve_recoverable_span(domain.into(), reserve, source, Rights::READ_WRITE, Fast)
        .unwrap();
    let terms = RecoveryAddress {
        context: owner.context(),
        span,
        address: InternalAddress::new(page + 8).into(),
        access: Rights::READ,
    };
    for outside in [address - 1, address + 2 * PAGE] {
        assert!(matches!(
            nest.request_recovery(
                RecoveryAddress {
                    address: InternalAddress::new(outside).into(),
                    ..terms
                },
                pager,
                Fast,
            ),
            Err(nest::Error::Scope)
        ));
    }
    limen_server::verification::check_delivery(owner, terms, pager, reserve, delivery_supplies);
    #[cfg(target_arch = "riscv64")]
    super::super::super::fault_delivery::check(
        nest,
        span,
        previous,
        reserve,
        peer,
        page,
        |request, inspect| {
            use super::super::super::projections as remote;
            static RACING: AccessPreparation = AccessPreparation::new();
            let (context, permit) = peer;
            let original = request.unwrap_or_else(|| {
                nest.request_recovery(RecoveryAddress { context, ..terms }, permit, Fast)
                    .unwrap()
            });
            let offered = RecoveryInput {
                held,
                publication,
                access: flat
                    .select_recoverable_shared(
                        held,
                        publication,
                        &select,
                        grants.peer,
                        bytes,
                        cell::AccessRequest::for_admitted(
                            context,
                            owner.qualification().id(),
                            Rights::READ_WRITE,
                        ),
                        &RACING,
                        Fast,
                    )
                    .unwrap(),
            };
            let mapping = remote::publish(context, original, offered, &RACING, permit).unwrap();
            remote::advance(mapping, ProjectionProgress::Active);
            inspect(true);
            if request.is_none() {
                let view = mapping;
                let narrow = owner
                    .nest()
                    .prepare_protect(view, 1, Rights::READ, permit)
                    .unwrap();
                remote::narrow(narrow, 2);
                remote::advance(view, ProjectionProgress::Pending);
                // The pending native change still owns the vacant address.
                inspect(false);
                remote::advance(view, ProjectionProgress::Active);
                inspect(false);
            }
            owner
                .nest()
                .retract_recovery(original, mapping.mapping())
                .unwrap();
            remote::advance(mapping, ProjectionProgress::Removed);
            if request.is_some() {
                inspect(false);
            }
            nest.acknowledge_recovery(
                original,
                Decision::Published {
                    input: offered,
                    projection: mapping,
                    revision: 1,
                },
            )
            .unwrap();
        },
        INITIAL_WORD,
        delivery_supplies,
    );
    check_publication(
        nest,
        owner,
        pager,
        #[cfg(target_arch = "riscv64")]
        peer,
        flat,
        held,
        publication,
        grants,
        select,
        bytes,
        page,
        wrong,
        load,
        terms,
        span,
        context_supply,
    );
}

#[inline(never)]
fn check_publication(
    nest: &'static Nest,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<ContextPermit>,
    #[cfg(target_arch = "riscv64")] peer: (nest::ContextId, pend::HoldingAccess<ContextPermit>),
    flat: &Flat,
    held: HeldAt,
    publication: ContentPublication,
    grants: NativeGrants,
    select: RecoveryHolding,
    bytes: ByteRange,
    page: u64,
    wrong: NonZeroU64,
    load: &impl Fn(u64) -> u64,
    terms: RecoveryAddress,
    span: SpanId,
    context_supply: &'static PendPool<ContextPermit>,
) {
    static INPUT: AccessPreparation = AccessPreparation::new();
    static SECOND: AccessPreparation = AccessPreparation::new();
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
    let qualification = owner.qualification().id();
    let prepare = |slot| {
        flat.select_recoverable_shared(
            held,
            publication,
            &select,
            grants.primary,
            bytes,
            cell::AccessRequest::for_admitted(terms.context, qualification, Rights::READ_WRITE),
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
        unsafe { owner.advance_projection(map, Fast) },
        Ok(ProjectionProgress::Active)
    );
    assert!(nest.recovery_ready(retry, Fast).unwrap());
    assert_eq!(load(page + 8), INITIAL_WORD);
    assert_eq!(load(page + PAGE - 8), FAR_WORD);
    #[cfg(target_arch = "riscv64")]
    {
        use super::super::super::projections as remote;
        static PEER_INPUT: AccessPreparation = AccessPreparation::new();
        let (context, peer_permit) = peer;
        let peer_attempt = nest
            .request_recovery(RecoveryAddress { context, ..terms }, peer_permit, Fast)
            .unwrap();
        let peer_input = RecoveryInput {
            access: flat
                .select_recoverable_shared(
                    held,
                    publication,
                    &select,
                    grants.peer,
                    bytes,
                    cell::AccessRequest::for_admitted(
                        context,
                        owner.qualification().id(),
                        Rights::READ,
                    ),
                    &PEER_INPUT,
                    Fast,
                )
                .unwrap(),
            ..input
        };
        assert_eq!(
            remote::publish(context, peer_attempt, peer_input, &PEER_INPUT, pager),
            Err(nest::Error::Scope)
        );
        assert_eq!(PEER_INPUT.observe(), Ok(Some(peer_input.access)));
        assert_eq!(nest.recovery_decision(peer_attempt), Ok(Decision::Waiting));
        let view =
            remote::publish(context, peer_attempt, peer_input, &PEER_INPUT, peer_permit).unwrap();
        assert_eq!(view.mapping(), map.mapping());
        assert_ne!(view, map);
        assert_eq!(view.context(), context);
        let head = owner
            .nest()
            .next_mapping_projection(map.mapping(), None)
            .unwrap();
        assert!(
            head == Some(view)
                || owner.nest().next_mapping_projection(map.mapping(), head) == Ok(Some(view))
        );
        assert!(!nest.recovery_ready(peer_attempt, Fast).unwrap());
        remote::advance(view, ProjectionProgress::Active);
        assert!(nest.recovery_ready(peer_attempt, Fast).unwrap());
        remote::read_word(page + 8, INITIAL_WORD);
        remote::read_word(page + PAGE - 8, FAR_WORD);
        owner.nest().unproject(view, 1).unwrap();
        remote::advance(view, ProjectionProgress::Removed);
        assert!(!nest.recovery_ready(peer_attempt, Fast).unwrap());
        assert!(nest.recovery_ready(retry, Fast).unwrap());
        let replacement = flat
            .select_recoverable_shared(
                held,
                publication,
                &select,
                grants.peer,
                bytes,
                cell::AccessRequest::for_admitted(
                    context,
                    owner.qualification().id(),
                    Rights::READ,
                ),
                &PEER_INPUT,
                Fast,
            )
            .unwrap();
        let select_view = owner
            .nest()
            .prepare_project(map.mapping(), context, peer_permit, Rights::READ)
            .unwrap();
        let replaced = remote::project_from(select_view, replacement, &PEER_INPUT).unwrap();
        assert_ne!(view, replaced);
        remote::advance(replaced, ProjectionProgress::Active);
        remote::read_word(page + 8, INITIAL_WORD);
        assert!(!nest.recovery_ready(peer_attempt, Fast).unwrap());
        owner.nest().unproject(replaced, 1).unwrap();
        remote::advance(replaced, ProjectionProgress::Removed);
        nest.acknowledge_recovery(
            peer_attempt,
            Decision::Published {
                input: peer_input,
                projection: view,
                revision: 1,
            },
        )
        .unwrap();
        write(
            "PASS recovery-peer independent-grant=1 same-mapping=1 native-reads=3 separate-retirement=1 replaced-view-rejected=1\n",
        );
    }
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
    static CONSUMER: HoldingSlot<ContextPermit> = HoldingSlot::new();
    let (consumer, close) = owner
        .nest()
        .derive_context(
            owner.id(),
            pager,
            context_supply,
            &CONSUMER,
            nest::ContextRights::only(nest::ContextOperation::Recover),
            Fast,
        )
        .unwrap();
    let waiting = nest.request_recovery(terms, consumer, Fast).unwrap();
    owner.nest().retract_recovery(retry, map.mapping()).unwrap();
    assert!(!nest.recovery_ready(second, Fast).unwrap());
    assert!(unsafe { owner.publish_recovery(waiting, other, &SECOND, pager, Fast) }.is_err());
    assert_eq!(
        unsafe { owner.advance_projection(map, Fast) },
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
        unsafe { owner.advance_projection(later, Fast) },
        Ok(ProjectionProgress::Active)
    );
    owner.nest().retract_recovery(retry, map.mapping()).unwrap();
    assert!(nest.recovery_ready(waiting, Fast).unwrap());
    close.revoke().unwrap();
    assert!(!nest.recovery_ready(waiting, Fast).unwrap());
    assert_eq!(
        nest.recovery_decision(waiting).unwrap(),
        Decision::Published {
            input: other,
            projection: later,
            revision: 1
        }
    );
    owner
        .nest()
        .retract_recovery(waiting, later.mapping())
        .unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(later, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    for (attempt, input, mapping) in [
        (retry, input, map),
        (second, other, map),
        (waiting, other, later),
    ] {
        nest.acknowledge_recovery(
            attempt,
            Decision::Published {
                input,
                projection: mapping,
                revision: 1,
            },
        )
        .unwrap();
        assert_eq!(nest.recovery_decision(attempt), Err(nest::Error::Gone));
    }
    #[cfg(target_arch = "riscv64")]
    {
        use super::super::super::projections as remote;
        static FIRST_ON_PEER: AccessPreparation = AccessPreparation::new();
        let (context, permit) = peer;
        let original = nest
            .request_recovery(RecoveryAddress { context, ..terms }, permit, Fast)
            .unwrap();
        let offered = RecoveryInput {
            access: flat
                .select_recoverable_shared(
                    held,
                    publication,
                    &select,
                    grants.peer,
                    bytes,
                    cell::AccessRequest::for_admitted(
                        context,
                        owner.qualification().id(),
                        Rights::READ,
                    ),
                    &FIRST_ON_PEER,
                    Fast,
                )
                .unwrap(),
            ..input
        };
        let relation = remote::publish(context, original, offered, &FIRST_ON_PEER, permit).unwrap();
        assert_eq!(relation.context(), context);
        remote::advance(relation, ProjectionProgress::Active);
        remote::read_word(page + 8, INITIAL_WORD);
        assert!(nest.recovery_ready(original, Fast).unwrap());
        owner
            .nest()
            .retract_recovery(original, relation.mapping())
            .unwrap();
        remote::advance(relation, ProjectionProgress::Removed);
        nest.acknowledge_recovery(
            original,
            Decision::Published {
                input: offered,
                projection: relation,
                revision: 1,
            },
        )
        .unwrap();
        write("PASS recovery-peer-first native-mapping=1 address-owner-retract=1\n");
    }
    consumer.release().unwrap();
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    write(
        "PASS recovery-publish originals=3 observe=1 retry=1 replay=1 retract=1 ready=1 independent-reuse=1\n",
    );
}
