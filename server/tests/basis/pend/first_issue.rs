use super::*;
use crate::metal::{
    memory::allocator::with_pend_pool,
    processor::executor::local,
    sync::treaty::{TurnMode, TurnWorkspace},
};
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
    let mut workspace = TurnWorkspace::<5>::new();
    let mut plan = workspace.plan();
    issuer.plan(offer, &consents, &mut plan)?;
    plan.insert(domain).expect("prepaid resource Turn");
    plan.acquire(TurnMode::Fast, |held| {
        let resource = held.access(domain).expect("joint resource Turn");
        if resource.is_some() {
            return Err(Error::Installed);
        }
        let issue = issuer.preflight(held, offer, SOURCE, PERMITS, consents)?;
        Ok(issue
            .publish(None, |held, id, _| {
                *held.access(domain).expect("joint resource Turn") = Some(id)
            })
            .0)
    })?
}

fn resolve(holding: Holding<u32, Permit>, issue: IssueId, source: u32) -> Result<Permit, Error> {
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
        let original = Box::leak(Box::new(FirstIssue::new()));
        let issuer = original.claim(supply).unwrap();
        assert!(matches!(original.claim(supply), Err(Error::Installed)));
        let first = Box::leak(Box::new(FirstReceiver::new()));
        let receiver = first.claim().unwrap();
        assert!(matches!(first.claim(), Err(Error::Installed)));
        let sibling = Box::leak(Box::new(FirstReceiver::new())).claim().unwrap();
        let domain = TurnLock::new(None);
        let offer = issuer.offer(SOURCE, PERMITS).unwrap();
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
        sibling.withdraw(old_two).unwrap();
        assert_eq!(
            sibling.0.acquire(|state| state.position.generation()),
            Ok(None)
        );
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
                crate::metal::memory::allocator::treaty::pool::Error::Full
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
        assert_eq!(
            sibling.0.acquire(|state| state.position.generation()),
            Ok(Some(Generation::FIRST))
        );
        assert_ne!(two.id().generation, Generation::FIRST);
        assert_eq!(issuer.resume().unwrap().unwrap().id(), offer.id());
        assert_eq!(sibling.resume().unwrap().unwrap().id(), two.id());
        assert!(matches!(sibling.read(ids[0]), Err(Error::Receiver)));
        assert_eq!(sibling.withdraw(two), Err(Error::Receiver));

        let (hold_content, content_revoker) = receiver.read(ids[0]).unwrap().unwrap();
        let (hold_recovery, _) = sibling.read(ids[1]).unwrap().unwrap();
        let other = Box::leak(Box::new(FirstIssue::new()))
            .claim(supply)
            .unwrap();
        let other_offer = other.offer(SOURCE, PERMITS).unwrap();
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
            crate::metal::identity::treaty::Slot::new(0).unwrap(),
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
        // Removing the effect edge does not return its retained reference.
        assert_eq!(receiver.acknowledge(ids[0]), Err(Error::References));
        drop(registered);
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
        assert_eq!(
            first
                .0
                .acquire(|state| matches!(state.record, ReceiveRecord::Vacant)),
            Ok(true)
        );
        assert!(matches!(receiver.read(ids[0]), Err(Error::Receiver)));
        assert_eq!(content_revoker.revoke(), Err(Error::Receiver));
        assert_eq!(
            resolve(hold_recovery, offer.id(), SOURCE),
            Ok(Permit::Recovery)
        );

        // Reuse the delivery position and issuer while the old sibling keeps
        // its independently published exact authorization until released.
        let next = issuer.offer(SOURCE, PERMITS).unwrap();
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
                crate::basis::pend::RetirementProgress::Reclaimed(_) => reclaimed += 1,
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
        let issuer = Box::leak(Box::new(FirstIssue::new()))
            .claim(supply)
            .unwrap();
        let receiver = Box::leak(Box::new(FirstReceiver::new())).claim().unwrap();
        let sibling = Box::leak(Box::new(FirstReceiver::new())).claim().unwrap();
        let domain = TurnLock::new(None);
        let offer = issuer.offer(SOURCE, PERMITS).unwrap();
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
        let (_, root) = receiver
            .0
            .acquire(|state| holding.original(state))
            .unwrap()
            .unwrap();

        let retire = || {
            let mut workspace = TurnWorkspace::<RECEIPT_TURNS>::new();
            let mut pins = [const { None }; RECEIPT_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            holding.plan_retirement(&mut plan)?;
            plan.acquire(TurnMode::Fast, |held| {
                holding.release_and_acknowledge_locked(held)
            })?
        };

        root.with_borrow(TurnMode::Fast, |_| {
            assert_eq!(retire(), Err(Error::References));
            assert!(receiver.read(ids[0]).unwrap().is_some());
            assert_eq!(resolve(holding, offer.id(), SOURCE), Ok(Permit::Content));
        })
        .unwrap();

        retire().unwrap();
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
                crate::basis::pend::RetirementProgress::Reclaimed(_) => reclaimed += 1,
                crate::basis::pend::RetirementProgress::More => {}
                crate::basis::pend::RetirementProgress::End => break,
            }
        }
        assert_eq!(reclaimed, 2);
        assert_eq!(material.capacity().unwrap().free, free);
    });
}

#[test]
fn pooled_last_holding_settles_the_origin_before_returning_material() {
    use crate::{
        basis::pend::{
            DistributionGate, HoldingSlot, RecordCursor, RetirementProgress, Root, RootSupply,
        },
        metal::{memory::allocator::with_pend_pool, processor::executor::local},
    };

    local::supply::<8>();
    with_pend_pool(|supply, material| {
        let owner = Box::leak(Box::new(Root::new()));
        let gate = Box::leak(Box::new(DistributionGate::new()));
        gate.open(Generation::FIRST);
        let receiver = Box::leak(Box::new(HoldingSlot::new()));
        let initial = RootSupply::new(supply, receiver);
        let free = material.capacity().unwrap().free;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        owner.plan(&mut plan);
        initial.plan(&mut plan);
        let (origin, root) = plan
            .acquire(TurnMode::Fast, |held| {
                let origin = owner.publish(held, gate, Generation::FIRST).unwrap();
                let (root, _) = initial.issue(held, origin, Permit::Content).unwrap();
                (origin, root)
            })
            .unwrap();
        let original = root.pend_id();
        assert_eq!(material.capacity().unwrap().free, free - 1);

        root.with_borrow(TurnMode::Fast, |_| {
            let mut work = TurnWorkspace::<4>::new();
            let mut pins = [const { None }; 1];
            let mut plan = work.plan_with_pins(&mut pins);
            root.plan_root_retirement(&mut plan).unwrap();
            plan.acquire(TurnMode::Fast, |held| {
                assert_eq!(
                    root.release_pooled_root_locked(held),
                    Err(Error::References)
                );
                assert_eq!(root.resolve(held), Ok(Permit::Content));
            })
            .unwrap();
        })
        .unwrap();

        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        root.plan_root_retirement(&mut plan).unwrap();
        plan.acquire(TurnMode::Fast, |held| {
            root.release_pooled_root_locked(held).unwrap();
            assert_eq!(root.release_locked(held), Err(Error::Exhausted));
            origin.revoke(held).unwrap();
            assert_eq!(origin.drained(held), Ok(true));
            origin.retire(held).unwrap();
        })
        .unwrap();
        assert_eq!(material.capacity().unwrap().free, free - 1);
        assert_eq!(
            supply.advance_detached_reclamation(&mut RecordCursor::default(), 64),
            Ok(RetirementProgress::Reclaimed(original))
        );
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
        let issuer = Box::leak(Box::new(FirstIssue::<u32, Permit, 1>::new()))
            .claim(supply)
            .unwrap();
        let original = Box::leak(Box::new(FirstReceiver::new())).claim().unwrap();
        let successor = Box::leak(Box::new(FirstReceiver::new())).claim().unwrap();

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
            let offer = issuer.offer(SOURCE, terms).unwrap();
            let accepted = [receiver
                .consent(offer, 0, SOURCE, terms[0], TurnMode::Fast)
                .unwrap()];
            let mut work = TurnWorkspace::<4>::new();
            let mut plan = work.plan();
            owner.plan(&mut plan);
            issuer.plan(offer, &accepted, &mut plan).unwrap();
            let (receipts, origin) = plan
                .acquire(TurnMode::Fast, |held| {
                    let candidate = owner.candidate(held).unwrap();
                    issuer
                        .preflight(held, offer, SOURCE, terms, accepted)
                        .unwrap()
                        .publish(Some(candidate), |held, _, [root]| {
                            let origin = owner.publish(held, gate, Generation::FIRST).unwrap();
                            assert!(origin == candidate);
                            origin.attach_first(held, root);
                            origin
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
