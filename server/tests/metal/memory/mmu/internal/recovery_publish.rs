//! Two independent original requests share the same exact Resident page.
use super::*;
use limen_server::basis::{
    mapping::{self, DeckPermit, NestReserve, NestStorage},
    pager::{RecoveryAddress, RecoveryDecision as Decision, RecoveryInput, delivery},
};
use limen_server::cross::custody::internal::Custody;

#[inline(never)]
pub(super) fn check(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<DeckPermit>,
    #[cfg(target_arch = "riscv64")] peer: (mapping::DeckId, pend::HoldingAccess<DeckPermit>),
    reserve: pend::HoldingAccess<NestReserve>,
    source: &hold::RecoveryWindow,
    flat: &Flat,
    held: HeldAt,
    publication: Publication,
    grants: NativeGrants,
    select: RecoveryHolding,
    bytes: ByteRange,
    address: u64,
    wrong: NonZeroU64,
    load: &impl Fn(u64) -> u64,
    deck_supply: &'static PendPool<DeckPermit>,
    #[cfg(target_arch = "riscv64")] reserve_supply: &'static PendPool<NestReserve>,
    delivery_supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    #[cfg(target_arch = "riscv64")] service_supplies: super::super::super::ServiceSupplies,
) {
    let domain = range(address, address + 2 * PAGE);
    let page = address + PAGE;
    #[cfg(target_arch = "riscv64")]
    let previous = {
        let previous = owner
            .reserve_span(limen_server::basis::nest::logical_range(domain))
            .unwrap();
        owner.nest().begin_release_span(previous).unwrap();
        owner.finish_release_span(previous).unwrap();
        previous
    };
    let span = owner
        .reserve_recoverable_span(
            limen_server::basis::nest::logical_range(domain),
            reserve,
            source,
            Rights::READ_WRITE,
            Fast,
        )
        .unwrap();
    let terms = RecoveryAddress {
        deck: owner.deck(),
        span,
        address: limen_server::basis::nest::logical_address(InternalAddress::new(page + 8)),
        access: Rights::READ,
    };
    for outside in [address - 1, address + 2 * PAGE] {
        assert!(matches!(
            nest.request_recovery(
                RecoveryAddress {
                    address: limen_server::basis::nest::logical_address(InternalAddress::new(
                        outside
                    )),
                    ..terms
                },
                pager,
                Fast,
            ),
            Err(mapping::Error::Scope)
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
            use super::super::super::internal_view as remote;
            static RACING: grip::Palm = grip::Palm::new();
            let (deck, permit) = peer;
            let original = request.unwrap_or_else(|| {
                nest.request_recovery(RecoveryAddress { deck, ..terms }, permit, Fast)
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
                        material::grip::Spec::for_admitted(
                            deck,
                            owner.qualification().id(),
                            Rights::READ_WRITE,
                        ),
                        &RACING,
                        Fast,
                    )
                    .unwrap(),
            };
            let mapped_view = remote::publish(deck, original, offered, &RACING, permit).unwrap();
            remote::advance(mapped_view, ViewProgress::Active);
            inspect(true);
            if request.is_none() {
                let view = mapped_view;
                let narrow = owner
                    .nest()
                    .prepare_protect(view, 1, Rights::READ, permit)
                    .unwrap();
                remote::narrow(narrow, 2);
                remote::advance(view, ViewProgress::Pending);
                // The pending native change still owns the vacant address.
                inspect(false);
                remote::advance(view, ViewProgress::Active);
                inspect(false);
            }
            owner
                .nest()
                .retract_recovery(original, mapped_view.memo())
                .unwrap();
            remote::advance(mapped_view, ViewProgress::Removed);
            if request.is_some() {
                inspect(false);
            }
            nest.acknowledge_recovery(
                original,
                Decision::Published {
                    input: offered,
                    view: mapped_view,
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
        deck_supply,
    );
    #[cfg(target_arch = "riscv64")]
    check_user_publication(
        nest,
        owner,
        pager,
        peer,
        reserve_supply,
        source,
        flat,
        held,
        publication,
        grants,
        select,
        bytes,
    );
    #[cfg(target_arch = "riscv64")]
    check_user_retry(
        nest,
        owner,
        peer,
        reserve_supply,
        source,
        flat,
        held,
        publication,
        grants.peer,
        select,
        bytes,
        delivery_supplies,
        service_supplies,
    );
}

#[cfg(target_arch = "riscv64")]
#[inline(never)]
fn check_user_retry(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    peer: (mapping::DeckId, pend::HoldingAccess<DeckPermit>),
    reserve_supply: &'static PendPool<NestReserve>,
    source: &hold::RecoveryWindow,
    flat: &Flat,
    held: HeldAt,
    publication: Publication,
    grant: HoldingAccess<CellPermit>,
    select: RecoveryHolding,
    bytes: ByteRange,
    delivery_supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    service_supplies: super::super::super::ServiceSupplies,
) {
    use super::super::super::{fault_delivery, internal_view as remote, smp};
    static RESERVE: HoldingSlot<NestReserve> = HoldingSlot::new();
    static INPUT: grip::Palm = grip::Palm::new();
    let domain = range(0x4000_6000, 0x4000_6000 + 2 * PAGE);
    let (reserve, _) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(reserve_supply, &RESERVE),
            limen_server::basis::nest::logical_range(domain),
            Fast,
        )
        .unwrap();
    let span = fault_delivery::check_user(
        nest,
        peer,
        limen_server::basis::nest::logical_range(domain),
        reserve,
        source,
        delivery_supplies,
        INITIAL_WORD,
        |access, span, attempt, resume| {
            let prepare = || RecoveryInput {
                held,
                publication,
                access: flat
                    .select_recoverable_shared(
                        held,
                        publication,
                        &select,
                        grant,
                        bytes,
                        material::grip::Spec::for_admitted(
                            peer.0,
                            owner.qualification().id(),
                            Rights::READ_WRITE,
                        ),
                        &INPUT,
                        Fast,
                    )
                    .unwrap(),
            };
            let input = prepare();
            let view = remote::publish(peer.0, attempt, input, &INPUT, peer.1).unwrap();
            remote::advance(view, ViewProgress::Active);
            resume();
            if access == fault_delivery::UserAccess::Read {
                smp::fault_work(fault_delivery::Step::StartPageableCall(
                    peer.0,
                    peer.1,
                    service_supplies.routes,
                ));
            }
            nest.retract_recovery(attempt, view.memo()).unwrap();
            remote::advance(view, ViewProgress::Removed);
            nest.acknowledge_recovery(
                attempt,
                Decision::Published {
                    input,
                    view,
                    revision: 1,
                },
            )
            .unwrap();
            if access == fault_delivery::UserAccess::Write {
                return;
            }
            let replacement = nest
                .request_recovery(
                    RecoveryAddress {
                        deck: peer.0,
                        span,
                        address: limen_server::basis::nest::logical_address(InternalAddress::new(
                            0x4000_7100,
                        )),
                        access: Rights::WRITE,
                    },
                    peer.1,
                    Fast,
                )
                .unwrap();
            let input = prepare();
            let next = remote::publish(peer.0, replacement, input, &INPUT, peer.1).unwrap();
            assert_ne!(view, next);
            remote::advance(next, ViewProgress::Active);
            smp::fault_work(fault_delivery::Step::FinishPageableCall);
            fault_delivery::check_deliveries(peer.0, peer.1, service_supplies);
            nest.retract_recovery(replacement, next.memo()).unwrap();
            remote::advance(next, ViewProgress::Removed);
            nest.acknowledge_recovery(
                replacement,
                Decision::Published {
                    input,
                    view: next,
                    revision: 1,
                },
            )
            .unwrap();
        },
    );
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    reserve.release().unwrap();
    reserve_authority::root(owner, reserve_supply, reserve.pend_id())
        .reclaim(Fast)
        .unwrap();
    write(
        "PASS pageable Call Buffer: live copy, same-address replacement rejected, original result recovered by Recall\n",
    );
    write(
        "PASS original User load/store left through Pager, blocked ordinary entry and retried exact PCs before Exit\n",
    );
}

#[cfg(target_arch = "riscv64")]
#[inline(never)]
fn check_user_publication(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<DeckPermit>,
    peer: (mapping::DeckId, pend::HoldingAccess<DeckPermit>),
    reserve_supply: &'static PendPool<NestReserve>,
    source: &hold::RecoveryWindow,
    flat: &Flat,
    held: HeldAt,
    publication: Publication,
    grants: NativeGrants,
    select: RecoveryHolding,
    bytes: ByteRange,
) {
    use super::super::super::user::check_recovered_read;
    static RESERVE: HoldingSlot<NestReserve> = HoldingSlot::new();
    static INPUT: grip::Palm = grip::Palm::new();
    static SECOND: grip::Palm = grip::Palm::new();
    // Vacant User pages on the original owned User leaf path. This exact
    // original Deck is the only audience authorized for these contents.
    let base = 0x4000_6000;
    let domain = range(base, base + 2 * PAGE);
    let address = base + PAGE + 8;
    let (reserve, _) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(reserve_supply, &RESERVE),
            limen_server::basis::nest::logical_range(domain),
            Fast,
        )
        .unwrap();
    let span = unsafe {
        owner.reserve_user_recoverable_span(
            limen_server::basis::nest::logical_range(domain),
            reserve,
            source,
            Rights::READ,
            Fast,
        )
    }
    .unwrap();
    let terms = RecoveryAddress {
        deck: owner.deck(),
        span,
        address: limen_server::basis::nest::logical_address(InternalAddress::new(address)),
        access: Rights::READ,
    };
    assert_eq!(
        nest.request_recovery(
            RecoveryAddress {
                deck: peer.0,
                ..terms
            },
            peer.1,
            Fast
        ),
        Err(mapping::Error::Scope)
    );
    let original = nest.request_recovery(terms, pager, Fast).unwrap();
    let prepare = |slot| RecoveryInput {
        held,
        publication,
        access: flat
            .select_recoverable_shared(
                held,
                publication,
                &select,
                grants.primary,
                bytes,
                material::grip::Spec::for_admitted(
                    terms.deck,
                    owner.qualification().id(),
                    Rights::READ,
                ),
                slot,
                Fast,
            )
            .unwrap(),
    };
    let input = prepare(&INPUT);
    let also = prepare(&SECOND);
    check_recovered_read(address, None);
    let view = unsafe { owner.publish_recovery(original, input, &INPUT, pager, Fast) }.unwrap();
    assert!(!nest.recovery_ready(original, Fast).unwrap());
    assert_eq!(
        unsafe { owner.advance_view(view, Fast) },
        Ok(ViewProgress::Active)
    );
    assert!(nest.recovery_ready(original, Fast).unwrap());
    check_recovered_read(address, Some(INITIAL_WORD));
    let second = nest.request_recovery(terms, pager, Fast).unwrap();
    assert_eq!(
        unsafe { owner.publish_recovery(second, also, &SECOND, pager, Fast) },
        Ok(view)
    );
    assert_eq!(SECOND.observe(), Ok(Some(also.access)));
    SECOND.cancel(also.access, Fast).unwrap();
    nest.retract_recovery(original, view.memo()).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(view, Fast) },
        Ok(ViewProgress::Removed)
    );
    check_recovered_read(address, None);
    assert!(!nest.recovery_ready(second, Fast).unwrap());
    for (attempt, input) in [(original, input), (second, also)] {
        nest.acknowledge_recovery(
            attempt,
            Decision::Published {
                input,
                view,
                revision: 1,
            },
        )
        .unwrap();
    }
    owner.nest().begin_release_span(span).unwrap();
    owner.finish_release_span(span).unwrap();
    reserve.release().unwrap();
    reserve_authority::root(owner, reserve_supply, reserve.pend_id())
        .reclaim(Fast)
        .unwrap();
    write(
        "PASS fixed User recovery source publishes readonly native memory only on its original Deck\n",
    );
}

#[inline(never)]
fn check_publication(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    pager: pend::HoldingAccess<DeckPermit>,
    #[cfg(target_arch = "riscv64")] peer: (mapping::DeckId, pend::HoldingAccess<DeckPermit>),
    flat: &Flat,
    held: HeldAt,
    publication: Publication,
    grants: NativeGrants,
    select: RecoveryHolding,
    bytes: ByteRange,
    page: u64,
    wrong: NonZeroU64,
    load: &impl Fn(u64) -> u64,
    terms: RecoveryAddress,
    span: SpanId,
    deck_supply: &'static PendPool<DeckPermit>,
) {
    static INPUT: grip::Palm = grip::Palm::new();
    static SECOND: grip::Palm = grip::Palm::new();
    let first = nest.request_recovery(terms, pager, Fast).unwrap();
    let second = nest.request_recovery(terms, pager, Fast).unwrap();
    let to_cancel = nest.request_recovery(terms, pager, Fast).unwrap();
    assert_eq!(
        nest.request_recovery(terms, pager, Fast),
        Err(mapping::Error::Capacity)
    );
    assert_eq!(
        nest.cancel_recovery(to_cancel, Fast),
        Ok(Decision::Cancelled)
    );
    nest.acknowledge_recovery(to_cancel, Decision::Cancelled)
        .unwrap();
    let retry = nest.retry_recovery(first, Fast).unwrap();
    assert_ne!(retry, first);
    assert_eq!(nest.recovery_decision(first), Err(mapping::Error::Gone));
    let qualification = owner.qualification().id();
    let prepare = |slot| {
        flat.select_recoverable_shared(
            held,
            publication,
            &select,
            grants.primary,
            bytes,
            material::grip::Spec::for_admitted(terms.deck, qualification, Rights::READ_WRITE),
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
        publication: Publication {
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
        Err(mapping::Error::Conflict)
    );
    assert!(!nest.recovery_ready(retry, Fast).unwrap());
    assert_eq!(
        unsafe { owner.advance_view(map, Fast) },
        Ok(ViewProgress::Active)
    );
    assert!(nest.recovery_ready(retry, Fast).unwrap());
    assert_eq!(load(page + 8), INITIAL_WORD);
    assert_eq!(load(page + PAGE - 8), FAR_WORD);
    #[cfg(target_arch = "riscv64")]
    {
        use super::super::super::internal_view as remote;
        static PEER_INPUT: grip::Palm = grip::Palm::new();
        let (deck, peer_permit) = peer;
        let peer_attempt = nest
            .request_recovery(RecoveryAddress { deck, ..terms }, peer_permit, Fast)
            .unwrap();
        let peer_input = RecoveryInput {
            access: flat
                .select_recoverable_shared(
                    held,
                    publication,
                    &select,
                    grants.peer,
                    bytes,
                    material::grip::Spec::for_admitted(
                        deck,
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
            remote::publish(deck, peer_attempt, peer_input, &PEER_INPUT, pager),
            Err(mapping::Error::Scope)
        );
        assert_eq!(PEER_INPUT.observe(), Ok(Some(peer_input.access)));
        assert_eq!(nest.recovery_decision(peer_attempt), Ok(Decision::Waiting));
        // A current peer permit does not authorize a different publication
        // of the same underlying bytes. The original Cell preparation and
        // request survive rejection even after staging the native leaf.
        let wrong_version = RecoveryInput {
            publication: stale.publication,
            ..peer_input
        };
        assert_eq!(
            remote::publish(deck, peer_attempt, wrong_version, &PEER_INPUT, peer_permit),
            Err(mapping::Error::Conflict)
        );
        assert_eq!(PEER_INPUT.observe(), Ok(Some(peer_input.access)));
        assert_eq!(nest.recovery_decision(peer_attempt), Ok(Decision::Waiting));
        assert!(nest.recovery_ready(retry, Fast).unwrap());
        let view =
            remote::publish(deck, peer_attempt, peer_input, &PEER_INPUT, peer_permit).unwrap();
        assert_eq!(view.memo(), map.memo());
        assert_ne!(view, map);
        assert_eq!(view.deck(), deck);
        let head = owner.nest().next_memo_view(map.memo(), None).unwrap();
        assert!(
            head == Some(view) || owner.nest().next_memo_view(map.memo(), head) == Ok(Some(view))
        );
        assert!(!nest.recovery_ready(peer_attempt, Fast).unwrap());
        remote::advance(view, ViewProgress::Active);
        assert!(nest.recovery_ready(peer_attempt, Fast).unwrap());
        remote::read_word(page + 8, INITIAL_WORD);
        remote::read_word(page + PAGE - 8, FAR_WORD);
        owner.nest().unproject(view, 1).unwrap();
        remote::advance(view, ViewProgress::Removed);
        assert!(!nest.recovery_ready(peer_attempt, Fast).unwrap());
        assert!(nest.recovery_ready(retry, Fast).unwrap());
        let replacement = flat
            .select_recoverable_shared(
                held,
                publication,
                &select,
                grants.peer,
                bytes,
                material::grip::Spec::for_admitted(deck, owner.qualification().id(), Rights::READ),
                &PEER_INPUT,
                Fast,
            )
            .unwrap();
        let select_view = owner
            .nest()
            .prepare_project(map.memo(), deck, peer_permit, Rights::READ)
            .unwrap();
        let replaced = remote::project_from(select_view, replacement, &PEER_INPUT).unwrap();
        assert_ne!(view, replaced);
        remote::advance(replaced, ViewProgress::Active);
        remote::read_word(page + 8, INITIAL_WORD);
        assert!(!nest.recovery_ready(peer_attempt, Fast).unwrap());
        owner.nest().unproject(replaced, 1).unwrap();
        remote::advance(replaced, ViewProgress::Removed);
        nest.acknowledge_recovery(
            peer_attempt,
            Decision::Published {
                input: peer_input,
                view,
                revision: 1,
            },
        )
        .unwrap();
        write(
            "PASS recovery-peer independent-grant=1 same-mapping=1 native-reads=3 separate-retirement=1 replaced-view-rejected=1 stale-projection-retained=1\n",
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
    static CONSUMER: HoldingSlot<DeckPermit> = HoldingSlot::new();
    let (consumer, close) = owner
        .nest()
        .locate(owner.id())
        .derive_deck(
            pager,
            deck_supply,
            &CONSUMER,
            mapping::DeckRights::only(mapping::DeckOperation::Recover),
            Fast,
        )
        .unwrap();
    let waiting = nest.request_recovery(terms, consumer, Fast).unwrap();
    owner.nest().retract_recovery(retry, map.memo()).unwrap();
    assert!(!nest.recovery_ready(second, Fast).unwrap());
    assert!(unsafe { owner.publish_recovery(waiting, other, &SECOND, pager, Fast) }.is_err());
    assert_eq!(
        unsafe { owner.advance_view(map, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        unsafe { owner.publish_recovery(retry, input, &INPUT, pager, Fast) },
        Ok(map)
    );
    assert_eq!(nest.recovery_decision(waiting), Ok(Decision::Waiting));
    let later = unsafe { owner.publish_recovery(waiting, other, &SECOND, pager, Fast) }.unwrap();
    assert_ne!(map, later);
    assert_eq!(
        unsafe { owner.advance_view(later, Fast) },
        Ok(ViewProgress::Active)
    );
    owner.nest().retract_recovery(retry, map.memo()).unwrap();
    assert!(nest.recovery_ready(waiting, Fast).unwrap());
    close.revoke().unwrap();
    assert!(!nest.recovery_ready(waiting, Fast).unwrap());
    assert_eq!(
        nest.recovery_decision(waiting).unwrap(),
        Decision::Published {
            input: other,
            view: later,
            revision: 1
        }
    );
    owner
        .nest()
        .retract_recovery(waiting, later.memo())
        .unwrap();
    assert_eq!(
        unsafe { owner.advance_view(later, Fast) },
        Ok(ViewProgress::Removed)
    );
    for (attempt, input, mapped_view) in [
        (retry, input, map),
        (second, other, map),
        (waiting, other, later),
    ] {
        nest.acknowledge_recovery(
            attempt,
            Decision::Published {
                input,
                view: mapped_view,
                revision: 1,
            },
        )
        .unwrap();
        assert_eq!(nest.recovery_decision(attempt), Err(mapping::Error::Gone));
    }
    #[cfg(target_arch = "riscv64")]
    {
        use super::super::super::internal_view as remote;
        static FIRST_ON_PEER: grip::Palm = grip::Palm::new();
        let (deck, permit) = peer;
        let original = nest
            .request_recovery(RecoveryAddress { deck, ..terms }, permit, Fast)
            .unwrap();
        let offered = RecoveryInput {
            access: flat
                .select_recoverable_shared(
                    held,
                    publication,
                    &select,
                    grants.peer,
                    bytes,
                    material::grip::Spec::for_admitted(
                        deck,
                        owner.qualification().id(),
                        Rights::READ,
                    ),
                    &FIRST_ON_PEER,
                    Fast,
                )
                .unwrap(),
            ..input
        };
        let relation = remote::publish(deck, original, offered, &FIRST_ON_PEER, permit).unwrap();
        assert_eq!(relation.deck(), deck);
        remote::advance(relation, ViewProgress::Active);
        remote::read_word(page + 8, INITIAL_WORD);
        assert!(nest.recovery_ready(original, Fast).unwrap());
        owner
            .nest()
            .retract_recovery(original, relation.memo())
            .unwrap();
        remote::advance(relation, ViewProgress::Removed);
        nest.acknowledge_recovery(
            original,
            Decision::Published {
                input: offered,
                view: relation,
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
