use super::*;
use crate::basis::pend::Error;
use crate::utils::sync::treaty::TurnLock;
use crate::utils::{
    allocator::with_pend_pool,
    sync::{
        local,
        treaty::{TurnMode, TurnWorkspace},
    },
};
use core::ptr;
use std::boxed::Box;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Permit {
    Content,
    Recovery,
}

const SOURCE: u32 = 42;
const PERMITS: [Permit; 2] = [Permit::Content, Permit::Recovery];
type TermsOffer = Offer<u32, Permit, 2>;
type ConsentPair = [Consent<u32, Permit>; 2];

fn issue_group(
    issuer: &Issuer<u32, Permit, 2>,
    offer: TermsOffer,
    consents: ConsentPair,
    domain: &TurnLock<Option<IssueId>>,
) -> Result<[ReceiveId; 2], Error> {
    let owner = Box::leak(Box::new(crate::basis::pend::Root::new()));
    let gate = Box::leak(Box::new(crate::basis::pend::DistributionGate::new()));
    gate.open(Generation::FIRST);
    let mut workspace = TurnWorkspace::<6>::new();
    let mut plan = workspace.plan();
    owner.plan(&mut plan);
    issuer.plan(offer, &consents, &mut plan)?;
    plan.insert(domain).expect("prepaid resource Turn");
    plan.acquire(TurnMode::Fast, |held| {
        let resource = held.access(domain).expect("joint resource Turn");
        if resource.is_some() {
            return Err(Error::Installed);
        }
        owner.check_capacity(held, 2)?;
        let prepared = issuer.preflight(held, offer, SOURCE, PERMITS, consents)?;
        let origin = owner.publish(held, gate, Generation::FIRST)?;
        Ok(origin.fixture_found(held, 2, |held, group| {
            prepared
                .publish_founding(held, group, |held, id, _| {
                    *held.access(domain).expect("joint resource Turn") = Some(id)
                })
                .0
        }))
    })?
}

fn resolve(
    holding: Receiver<u32, Permit, Handle>,
    issue: IssueId,
    source: u32,
) -> Result<Permit, Error> {
    let mut workspace = TurnWorkspace::<RECEIPT_TURNS>::new();
    let mut pins = [const { None }; RECEIPT_PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    holding.plan(&mut plan)?;
    plan.acquire(TurnMode::Fast, |held| holding.resolve(held, issue, source))?
}

#[test]
fn exact_consent_and_real_domain_publish_are_atomic() {
    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let original = Box::leak(Box::new(Group::new()));
        let issuer = original.claim(supply).unwrap();
        assert!(matches!(original.claim(supply), Err(Error::Installed)));
        let first = Box::leak(Box::new(Target::new()));
        let receiver = first.claim().unwrap();
        assert!(matches!(first.claim(), Err(Error::Installed)));
        let sibling = Box::leak(Box::new(Target::new())).claim().unwrap();
        let domain = TurnLock::new(None);
        let offer = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        assert_eq!(offer.terms(1), Ok((SOURCE, Permit::Recovery)));
        assert!(matches!(
            receiver.consent(offer, 0, SOURCE + 1, Permit::Content, TurnMode::Fast),
            Err(Error::Receiver),
        ));
        assert!(matches!(
            receiver.consent(offer, 0, SOURCE, Permit::Recovery, TurnMode::Fast),
            Err(Error::Receiver),
        ));
        let one = receiver
            .consent(offer, 0, SOURCE, Permit::Content, TurnMode::Fast)
            .unwrap();
        assert_eq!(
            receiver
                .consent(offer, 0, SOURCE, Permit::Content, TurnMode::Fast)
                .unwrap()
                .id(),
            one.id(),
        );
        let old_two = sibling
            .consent(offer, 1, SOURCE, Permit::Recovery, TurnMode::Fast)
            .unwrap();
        assert_eq!(
            issue_group(&issuer, offer, [one, one], &domain),
            Err(Error::Receiver)
        );
        // Both tokens have the correct issue and ordered role, but name
        // different generations of the same physical receiving position.
        receiver.withdraw(one).unwrap();
        let reused = receiver
            .consent(offer, 1, SOURCE, Permit::Recovery, TurnMode::Fast)
            .unwrap();
        assert_ne!(reused.id(), one.id());
        assert_eq!(
            issue_group(&issuer, offer, [one, reused], &domain),
            Err(Error::Receiver)
        );
        assert_eq!(domain.acquire(|id| *id), Ok(None));
        assert_eq!(offer.receipt(), Ok(None));
        receiver.withdraw(reused).unwrap();
        let one = receiver
            .consent(offer, 0, SOURCE, Permit::Content, TurnMode::Fast)
            .unwrap();
        sibling.withdraw(old_two).unwrap();
        assert_eq!(sibling.holding_generation_for_test(), Ok(None));
        assert_eq!(
            issue_group(&issuer, offer, [one, old_two], &domain),
            Err(Error::Receiver)
        );
        assert_eq!(domain.acquire(|id| *id), Ok(None));
        assert_eq!(offer.receipt(), Ok(None));
        assert!(matches!(receiver.read(one.id()), Err(Error::Receiver)));

        let two = sibling
            .consent(offer, 1, SOURCE, Permit::Recovery, TurnMode::Fast)
            .unwrap();
        assert_ne!(two.id(), old_two.id());
        assert_eq!(
            issue_group(&issuer, offer, [one, old_two], &domain),
            Err(Error::Receiver)
        );
        let free = material.capacity().unwrap().free;
        let mut reservations = std::vec::Vec::new();
        for _ in 1..free {
            let mut reservation = None;
            material.reserve(&mut reservation).unwrap();
            reservations.push(reservation.unwrap());
        }
        assert_eq!(
            issue_group(&issuer, offer, [one, two], &domain),
            Err(Error::Pool(
                crate::utils::allocator::treaty::pool::Error::Full
            ))
        );
        assert_eq!(domain.acquire(|id| *id), Ok(None));
        assert_eq!(offer.receipt(), Ok(None));
        for reservation in reservations {
            reservation.cancel().ok().unwrap();
        }
        assert_eq!(material.capacity().unwrap().free, free);
        let ids = issue_group(&issuer, offer, [one, two], &domain).unwrap();
        assert_eq!(material.capacity().unwrap().free, free - 2);
        assert_eq!(ids, [one.id(), two.id()]);
        assert_eq!(domain.acquire(|id| *id), Ok(Some(offer.id())));
        assert_eq!(offer.receipt(), Ok(Some(ids)));
        assert_eq!(offer.terms(0), Ok((SOURCE, PERMITS[0])));
        assert_eq!(offer.terms(1), Ok((SOURCE, PERMITS[1])));
        assert_eq!(
            sibling.holding_generation_for_test(),
            Ok(Some(Generation::FIRST))
        );
        assert_ne!(two.id().generation, Generation::FIRST);
        assert_eq!(issuer.resume().unwrap().unwrap().id(), offer.id());
        assert_eq!(sibling.resume().unwrap().unwrap().id(), two.id());
        assert!(matches!(sibling.read(ids[0]), Err(Error::Receiver)));
        assert_eq!(sibling.withdraw(two), Err(Error::Receiver));

        let (hold_content, content_revoker) = receiver.read(ids[0]).unwrap().unwrap();
        let (hold_recovery, _) = sibling.read(ids[1]).unwrap().unwrap();
        // Receipt and installation generations advance independently.
        // Withdrawing a consent did not install a holding in the sibling.
        let installation = hold_recovery.access().unwrap().identity();
        assert!(installation != hold_content.access().unwrap().identity());
        assert!(
            installation
                == sibling
                    .read(ids[1])
                    .unwrap()
                    .unwrap()
                    .0
                    .access()
                    .unwrap()
                    .identity()
        );
        let local = hold_content.handle();
        assert_eq!(core::mem::size_of_val(&local), core::mem::size_of::<u32>());
        assert_eq!(receiver.lookup(local).unwrap().id(), ids[0]);
        let other = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let other_offer = other.fixture_offer(SOURCE, PERMITS).unwrap();
        assert_eq!(
            resolve(hold_content, other_offer.id(), SOURCE),
            Err(Error::Receiver)
        );
        assert_eq!(
            resolve(hold_content, offer.id(), SOURCE + 1),
            Err(Error::Receiver)
        );
        assert_eq!(
            resolve(hold_content, offer.id(), SOURCE),
            Ok(Permit::Content)
        );
        let content = hold_content.reference();
        assert!(content != hold_recovery.reference());
        let observe = |issue, source, permit| {
            let mut workspace = TurnWorkspace::<RECEIPT_TURNS>::new();
            let mut pins = [const { None }; RECEIPT_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            content.plan(&mut plan)?;
            plan.acquire(TurnMode::Fast, |held| {
                content.validate_permit(held, issue, source, permit)
            })?
        };
        assert_eq!(
            observe(other_offer.id(), SOURCE, Permit::Content),
            Err(Error::Receiver)
        );
        assert_eq!(
            observe(offer.id(), SOURCE, Permit::Recovery),
            Err(Error::Receiver)
        );
        assert_eq!(observe(offer.id(), SOURCE, Permit::Content), Ok(()));
        assert_eq!(receiver.acknowledge(ids[0]), Err(Error::Receiver));

        let target = crate::basis::pend::UseTarget::new::<u32>(
            ptr::from_ref(&domain).addr(),
            Generation::FIRST,
            crate::utils::identity::treaty::Slot::new(0).unwrap(),
            Generation::FIRST,
        );
        let registered = {
            let mut work = TurnWorkspace::<RECEIPT_TURNS>::new();
            let mut pins = [const { None }; RECEIPT_PINS];
            let mut plan = work.plan_with_pins(&mut pins);
            hold_content.plan(&mut plan).unwrap();
            plan.acquire(TurnMode::Fast, |held| {
                hold_content
                    .prepare_use(held, target)
                    .unwrap()
                    .publish(held)
            })
            .unwrap()
        };
        assert_eq!(receiver.acknowledge(ids[0]), Err(Error::References));
        content_revoker.revoke().unwrap();
        assert_eq!(receiver.acknowledge(ids[0]), Err(Error::References));
        assert_eq!(
            observe(offer.id(), SOURCE, Permit::Content),
            Err(Error::Revoked)
        );
        assert_eq!(
            resolve(hold_content, offer.id(), SOURCE),
            Err(Error::Revoked)
        );
        assert_eq!(
            resolve(hold_recovery, offer.id(), SOURCE),
            Ok(Permit::Recovery)
        );

        hold_content.release().unwrap();
        assert_eq!(receiver.acknowledge(ids[0]), Err(Error::References));
        let registration = registered.locator();
        {
            let mut work = TurnWorkspace::<2>::new();
            let mut pins = [const { None }; 1];
            let mut plan = work.plan_with_pins(&mut pins);
            registration.plan_retirement(&mut plan).unwrap();
            plan.acquire(TurnMode::Fast, |held| registration.unregister(held))
                .unwrap()
                .unwrap();
        }
        assert_eq!(hold_content.release(), Err(Error::Exhausted));
        assert!(receiver.read(ids[0]).unwrap().is_none());
        assert_eq!(
            resolve(hold_content, offer.id(), SOURCE),
            Err(Error::Exhausted)
        );
        assert_eq!(offer.receipt(), Ok(Some(ids)));
        assert_eq!(
            issuer.acknowledge(offer, [ids[1], ids[0]]),
            Err(Error::Receiver)
        );
        issuer.acknowledge(offer, ids).unwrap();
        assert_eq!(offer.receipt(), Err(Error::Receiver));
        assert!(receiver.read(ids[0]).unwrap().is_none());
        receiver.acknowledge(ids[0]).unwrap();
        // Unregister settled the effect. The previous owner has no access
        // to the detached root even if its token still exists.
        let mut work = TurnWorkspace::<2>::new();
        let mut pins = [None];
        assert_eq!(
            registered
                .locator()
                .plan_retirement(&mut work.plan_with_pins(&mut pins)),
            Err(Error::Receiver)
        );
        assert!(matches!(receiver.lookup(local), Err(Error::Receiver)));
        assert_eq!(first.is_vacant_for_test(), Ok(true));
        assert!(matches!(receiver.read(ids[0]), Err(Error::Receiver)));
        assert_eq!(content_revoker.revoke(), Err(Error::Receiver));
        assert_eq!(
            resolve(hold_recovery, offer.id(), SOURCE),
            Ok(Permit::Recovery)
        );

        // Reuse the delivery position and issuer while the old sibling keeps
        // its independently published exact authorization until released.
        let next = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        let renewed = receiver
            .consent(next, 0, SOURCE, Permit::Content, TurnMode::Fast)
            .unwrap();
        assert_ne!(next.id(), offer.id());
        assert_ne!(renewed.id(), ids[0]);
        assert_eq!(
            observe(next.id(), SOURCE, Permit::Content),
            Err(Error::Receiver)
        );
        assert_eq!(content_revoker.revoke(), Err(Error::Receiver));
        hold_recovery.release().unwrap();
        sibling.acknowledge(ids[1]).unwrap();
        issuer.withdraw(next).unwrap();
        receiver.withdraw(renewed).unwrap();
        let mut cursor = crate::basis::pend::RecordCursor::default();
        let mut reclaimed = 0;
        for _ in 0..64 {
            match supply
                .advance_detached_reclamation(&mut cursor, 64)
                .unwrap()
            {
                crate::basis::pend::RetirementProgress::Found(_) => reclaimed += 1,
                crate::basis::pend::RetirementProgress::More => {}
                crate::basis::pend::RetirementProgress::End => break,
            }
        }
        assert_eq!(reclaimed, 2);
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn joint_last_holding_retirement_refuses_before_consuming_a_retained_root() {
    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let issuer = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let receiver = Box::leak(Box::new(Target::new())).claim().unwrap();
        let sibling = Box::leak(Box::new(Target::new())).claim().unwrap();
        let domain = TurnLock::new(None);
        let offer = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        let one = receiver
            .consent(offer, 0, SOURCE, Permit::Content, TurnMode::Fast)
            .unwrap();
        let two = sibling
            .consent(offer, 1, SOURCE, Permit::Recovery, TurnMode::Fast)
            .unwrap();
        let free = material.capacity().unwrap().free;
        let ids = issue_group(&issuer, offer, [one, two], &domain).unwrap();
        assert_eq!(material.capacity().unwrap().free, free - 2);
        let (holding, _) = receiver.read(ids[0]).unwrap().unwrap();
        let root = holding.access().unwrap();

        let retire = |issue, source, index| {
            let mut workspace = TurnWorkspace::<RECEIPT_TURNS>::new();
            let mut pins = [const { None }; RECEIPT_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            let original = receiver
                .plan_retirement(source, index, &mut plan)?
                .ok_or(Error::Receiver)?;
            assert_eq!(original.id(), ids[0]);
            plan.acquire(TurnMode::Fast, |held| {
                original.release_and_acknowledge_locked(held, issue, source)
            })?
        };
        let other = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let wrong = other.fixture_offer(SOURCE, PERMITS).unwrap();
        assert_eq!(retire(wrong.id(), SOURCE, 0), Err(Error::Receiver));
        assert_eq!(retire(offer.id(), SOURCE + 1, 0), Err(Error::Receiver));
        assert_eq!(retire(offer.id(), SOURCE, 1), Err(Error::Receiver));
        assert_eq!(resolve(holding, offer.id(), SOURCE), Ok(Permit::Content));
        other.withdraw(wrong).unwrap();

        root.with_borrow(TurnMode::Fast, |_| {
            assert_eq!(retire(offer.id(), SOURCE, 0), Err(Error::References));
            assert!(receiver.read(ids[0]).unwrap().is_some());
            assert_eq!(resolve(holding, offer.id(), SOURCE), Ok(Permit::Content));
        })
        .unwrap();

        retire(offer.id(), SOURCE, 0).unwrap();
        assert_eq!(retire(offer.id(), SOURCE, 0), Err(Error::Receiver));
        assert!(matches!(receiver.read(ids[0]), Err(Error::Receiver)));
        let (other, _) = sibling.read(ids[1]).unwrap().unwrap();
        assert_eq!(resolve(other, offer.id(), SOURCE), Ok(Permit::Recovery));
        other.release().unwrap();
        sibling.acknowledge(ids[1]).unwrap();
        issuer.acknowledge(offer, ids).unwrap();
        let mut cursor = crate::basis::pend::RecordCursor::default();
        let mut reclaimed = 0;
        for _ in 0..64 {
            match supply
                .advance_detached_reclamation(&mut cursor, 64)
                .unwrap()
            {
                crate::basis::pend::RetirementProgress::Found(_) => reclaimed += 1,
                crate::basis::pend::RetirementProgress::More => {}
                crate::basis::pend::RetirementProgress::End => break,
            }
        }
        assert_eq!(reclaimed, 2);
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn independent_pool_return_precedes_original_receipt_acknowledgement() {
    use crate::basis::pend::{DistributionGate, RecordCursor, RecordDiscovery, Root};

    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let owner = Box::leak(Box::new(Root::new()));
        let gate = Box::leak(Box::new(DistributionGate::new()));
        gate.open(Generation::FIRST);
        let issuer = Box::leak(Box::new(Group::<u32, Permit, 1>::new()))
            .claim(supply)
            .unwrap();
        let original = Box::leak(Box::new(Target::new())).claim().unwrap();
        let successor = Box::leak(Box::new(Target::new())).claim().unwrap();

        // Keep exactly one real record position available. A later issue
        // cannot choose another slot to hide a stale-publication mistake.
        let free = material.capacity().unwrap().free;
        let mut reservations = std::vec::Vec::new();
        for _ in 1..free {
            let mut reservation = None;
            material.reserve(&mut reservation).unwrap();
            reservations.push(reservation.unwrap());
        }
        let publish = |receiver: &Receiver<u32, Permit>| {
            let terms = [Permit::Content];
            let offer = issuer.fixture_offer(SOURCE, terms).unwrap();
            let accepted = [receiver
                .consent(offer, 0, SOURCE, terms[0], TurnMode::Fast)
                .unwrap()];
            let mut work = TurnWorkspace::<4>::new();
            let mut plan = work.plan();
            owner.plan(&mut plan);
            issuer.plan(offer, &accepted, &mut plan).unwrap();
            let (receipts, origin) = plan
                .acquire(TurnMode::Fast, |held| {
                    let prepared = issuer
                        .preflight(held, offer, SOURCE, terms, accepted)
                        .unwrap();
                    let origin = owner.publish(held, gate, Generation::FIRST).unwrap();
                    origin.fixture_found(held, 1, |held, group| {
                        prepared.publish_founding(held, group, |_, _, _| origin)
                    })
                })
                .unwrap();
            issuer.acknowledge(offer, receipts).unwrap();
            (receipts[0], origin, offer.id())
        };

        let (old, origin, issue) = publish(&original);
        let (holding, _) = original.read(old).unwrap().unwrap();
        assert_eq!(resolve(holding, issue, SOURCE), Ok(Permit::Content));
        holding.release().unwrap();

        let RecordDiscovery::Found(record) = supply
            .discover_root(origin, &mut RecordCursor::default(), 64)
            .unwrap()
        else {
            panic!("original Origin's retained record");
        };
        let old_id = record.pend_id();
        record.reclaim(TurnMode::Fast).unwrap();
        assert_eq!(material.capacity().unwrap().free, 1);
        assert!(original.read(old).unwrap().is_none());

        let retire = |origin: crate::basis::pend::RootRef| {
            let mut work = TurnWorkspace::<1>::new();
            let mut plan = work.plan();
            origin.plan(&mut plan);
            plan.acquire(TurnMode::Fast, |held| {
                origin.revoke(held).unwrap();
                assert_eq!(origin.drained(held), Ok(true));
                origin.retire(held).unwrap();
            })
            .unwrap();
        };
        retire(origin);

        let (new, next_origin, next_issue) = publish(&successor);
        let (next, _) = successor.read(new).unwrap().unwrap();
        let RecordDiscovery::Found(record) = supply
            .discover_root(next_origin, &mut RecordCursor::default(), 64)
            .unwrap()
        else {
            panic!("new Origin's retained record");
        };
        assert_ne!(record.pend_id(), old_id);
        assert_eq!(material.capacity().unwrap().free, 0);

        // The old receipt survives physical return, even when the same
        // typed position and original Origin have already been reused.
        original.acknowledge(old).unwrap();
        assert!(matches!(original.read(old), Err(Error::Receiver)));
        assert_eq!(resolve(next, next_issue, SOURCE), Ok(Permit::Content));
        assert_eq!(material.capacity().unwrap().free, 0);

        next.release().unwrap();
        successor.acknowledge(new).unwrap();
        retire(next_origin);
        record.reclaim(TurnMode::Fast).unwrap();
        for reservation in reservations {
            reservation.cancel().ok().unwrap();
        }
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn terminal_offer_and_consent_generations_refuse_without_minting_holdings() {
    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let slot = Box::leak(Box::new(Group::<u32, Permit, 2>::new()));
        let issuer = slot.claim(supply).unwrap();
        let receive = Box::leak(Box::new(Target::new()));
        let receiver = receive.claim().unwrap();
        let free = material.capacity().unwrap().free;
        let offer = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        receive.exhaust_generation_for_test().unwrap();
        assert!(matches!(
            receiver.consent(offer, 0, SOURCE, Permit::Content, TurnMode::Slow),
            Err(Error::IdentityExhausted)
        ));
        assert!(receive.is_vacant_for_test().unwrap());
        issuer.withdraw(offer).unwrap();
        slot.exhaust_generation_for_test().unwrap();
        assert!(matches!(
            issuer.fixture_offer(SOURCE, PERMITS),
            Err(Error::IdentityExhausted)
        ));
        assert!(issuer.resume().unwrap().is_none());
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn recipient_can_settle_and_reuse_before_sender_forgets_the_original_delivery() {
    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let free = material.capacity().unwrap().free;
        let issuer = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let other = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let receivers = [(); 2].map(|_| Box::leak(Box::new(Target::new())).claim().unwrap());
        let domain = TurnLock::new(None);
        let offer = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        let accepted = core::array::from_fn(|i| {
            receivers[i]
                .consent(offer, i, SOURCE, PERMITS[i], TurnMode::Fast)
                .unwrap()
        });
        let ids = issue_group(&issuer, offer, accepted, &domain).unwrap();
        let (first, revoke) = receivers[0].read(ids[0]).unwrap().unwrap();
        let (sibling, _) = receivers[1].read(ids[1]).unwrap().unwrap();
        first.release().unwrap();
        revoke.revoke().unwrap();
        receivers[0].acknowledge(ids[0]).unwrap();

        let next = other.fixture_offer(SOURCE, PERMITS).unwrap();
        let renewed = receivers[0]
            .consent(next, 0, SOURCE, PERMITS[0], TurnMode::Fast)
            .unwrap();
        assert_ne!(renewed.id(), ids[0]);
        assert_eq!(offer.receipt(), Ok(Some(ids)));
        assert_eq!(other.acknowledge(offer, ids), Err(Error::Receiver));
        assert_eq!(revoke.revoke(), Err(Error::Receiver));
        assert_eq!(first.release(), Err(Error::Receiver));
        assert_eq!(receivers[0].acknowledge(ids[0]), Err(Error::Receiver));

        issuer.acknowledge(offer, ids).unwrap();
        assert_eq!(receivers[0].resume().unwrap().unwrap().id(), renewed.id());
        assert_eq!(resolve(sibling, offer.id(), SOURCE), Ok(Permit::Recovery));
        receivers[0].withdraw(renewed).unwrap();
        other.withdraw(next).unwrap();
        sibling.release().unwrap();
        receivers[1].acknowledge(ids[1]).unwrap();
        let mut cursor = crate::basis::pend::RecordCursor::default();
        for _ in 0..64 {
            if matches!(
                supply
                    .advance_detached_reclamation(&mut cursor, 64)
                    .unwrap(),
                crate::basis::pend::RetirementProgress::End
            ) {
                break;
            }
        }
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn identical_terms_cannot_rebind_consent_to_a_reused_offer() {
    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let free = material.capacity().unwrap().free;
        let issuer = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let receiver = Box::leak(Box::new(Target::new())).claim().unwrap();
        let sibling = Box::leak(Box::new(Target::new())).claim().unwrap();
        let old = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        let consent = receiver
            .consent(old, 0, SOURCE, PERMITS[0], TurnMode::Fast)
            .unwrap();
        issuer.withdraw(old).unwrap();
        let current = issuer.fixture_offer(SOURCE, PERMITS).unwrap();
        assert_ne!(old.id(), current.id());
        assert_eq!(old.terms(0), Err(Error::Receiver));
        assert!(matches!(
            receiver.consent(current, 0, SOURCE, PERMITS[0], TurnMode::Fast),
            Err(Error::Installed)
        ));
        let second = sibling
            .consent(current, 1, SOURCE, PERMITS[1], TurnMode::Fast)
            .unwrap();
        let domain = TurnLock::new(None);
        assert_eq!(
            issue_group(&issuer, current, [consent, second], &domain),
            Err(Error::Receiver)
        );
        assert_eq!(domain.acquire(|original| *original), Ok(None));
        assert_eq!(material.capacity().unwrap().free, free);
        assert_eq!(current.receipt(), Ok(None));
        let resumed = receiver.resume().unwrap().unwrap();
        assert_eq!(resumed.id(), consent.id());
        receiver.withdraw(resumed).unwrap();
        sibling.withdraw(second).unwrap();
        issuer.withdraw(current).unwrap();
    });
}

#[test]
fn identical_permits_still_require_the_original_ordinal_before_receiver_acquisition() {
    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let free = material.capacity().unwrap().free;
        let issuer = Box::leak(Box::new(Group::new())).claim(supply).unwrap();
        let targets = [(); 2].map(|_| &*Box::leak(Box::new(Target::new())));
        let receivers = targets.map(|target| target.claim().unwrap());
        let same = [Permit::Content; 2];
        let offer = issuer.fixture_offer(SOURCE, same).unwrap();
        let consents = core::array::from_fn(|i| {
            receivers[i]
                .consent(offer, i, SOURCE, same[i], TurnMode::Fast)
                .unwrap()
        });
        let [first, second] = consents;

        // Planning must reject a wrong role without acquiring its busy
        // receiver, even when its permit is identical to the expected one.
        targets[1]
            .0
            .acquire(|_| {
                let mut work = TurnWorkspace::<6>::new();
                let mut plan = work.plan();
                assert_eq!(
                    issuer.plan(offer, &[second, first], &mut plan),
                    Err(Error::Receiver)
                );
            })
            .unwrap();

        let mut work = TurnWorkspace::<6>::new();
        let mut plan = work.plan();
        issuer.plan(offer, &consents, &mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            assert!(matches!(
                issuer.preflight(held, offer, SOURCE, same, [second, first]),
                Err(Error::Receiver)
            ));
            issuer
                .preflight(held, offer, SOURCE, same, consents)
                .unwrap();
        })
        .unwrap();
        assert_eq!(offer.receipt(), Ok(None));
        assert_eq!(material.capacity().unwrap().free, free);
        for (receiver, consent) in receivers.into_iter().zip(consents) {
            let resumed = receiver.resume().unwrap().unwrap();
            assert_eq!(resumed.id(), consent.id());
            receiver.withdraw(resumed).unwrap();
        }
        issuer.withdraw(offer).unwrap();
    });
}
