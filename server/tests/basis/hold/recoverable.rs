use super::*;
use crate::basis::hold::{FlatRight, Phase, SlotStorage};
use crate::basis::hold::{RecoveryIssue, RecoveryReceiver};
use crate::basis::pend::{HoldingSlot, RootSupply};
use std::boxed::Box;

#[test]
fn exact_group_publishes_empty_recoverable_flat_and_the_actual_delete_owner() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<{ RECOVERY_ROLE_COUNT + 8 }>();
        let mode = TurnMode::Fast;
        let target = Box::leak(Box::new(RecoveryReceiver::new()));
        let owner = FlatRetirement::with_recovery(target).unwrap();
        let owner = Box::leak(Box::new(owner));
        let recovery_delete = owner.delete_receiver().unwrap();
        assert!(target.claim().is_err());
        assert!(FlatRetirement::with_recovery(target).is_err());
        let wrong_owner =
            FlatRetirement::with_recovery(Box::leak(Box::new(RecoveryReceiver::new()))).unwrap();
        let wrong_owner = Box::leak(Box::new(wrong_owner));
        let wrong_delete = wrong_owner.delete_receiver().unwrap();
        let storage = Box::leak(Box::new(SlotStorage::<2>::new()));
        let slot = Box::leak(Box::new(FlatStorage::new(storage).unwrap()));
        let content = Box::leak(Box::new(ContentStorage::<2>::new()));
        let pages = PageCount::new(2);
        let granule = PageSize::new(4096).unwrap();
        let (home, object) =
            crate::basis::hold::FlatStorage::recovery_home::<{ RECOVERY_ROLE_COUNT + 4 }>();
        let pending = slot
            .prepare_recoverable(home.directory(), object, pages, granule, false, content)
            .unwrap_or_else(|(error, _)| panic!("Recoverable preparation: {error:?}"));
        let funding = crate::utils::allocator::fund_pend_pool();
        let issuer = Box::leak(Box::new(RecoveryIssue::new()))
            .claim(funding.supply)
            .unwrap();
        let free = funding.records.capacity().unwrap().free;
        let offer = pending.offer(&issuer).unwrap();
        let participants: [_; DELETE_POSITION] = core::array::from_fn(|_| {
            Box::leak(Box::new(RecoveryReceiver::new()))
                .claim()
                .unwrap()
        });
        let (id, delete_permit) = offer.terms(DELETE_POSITION).unwrap();
        assert_eq!(id, pending.id());
        let wrong = wrong_delete
            .consent(offer, id, delete_permit, mode)
            .unwrap();
        let consents = core::array::from_fn(|position| {
            if position == DELETE_POSITION {
                return wrong;
            }
            let (id, permit) = offer.terms(position).unwrap();
            participants[position]
                .consent(offer, position, id, permit, mode)
                .unwrap()
        });
        assert!(matches!(
            pending.publish(&issuer, offer, consents, owner, mode),
            Err(Error::Scope)
        ));
        let ordinary = Box::leak(Box::new(FlatRetirement::new()));
        assert!(ordinary.delete_receiver().is_none());
        assert!(matches!(
            pending.publish(&issuer, offer, consents, ordinary, mode),
            Err(Error::Scope)
        ));
        assert_eq!(offer.receipt(), Ok(None));
        assert!(owner.resume().unwrap().is_none());
        assert!(ordinary.resume().unwrap().is_none());
        wrong_delete.withdraw(wrong).unwrap();

        let spare = Box::leak(Box::new(ContentStorage::<2>::new()));
        let address = core::ptr::from_mut(&mut *spare).addr();
        let competing = slot
            .prepare_recoverable(home.directory(), object, pages, granule, false, spare)
            .ok()
            .unwrap();
        assert_eq!(competing.id(), pending.id());
        assert!(matches!(
            competing.offer(&issuer),
            Err(Error::Pend(crate::basis::pend::Error::Installed))
        ));
        assert_eq!(pending.offer(&issuer).unwrap().id(), offer.id());
        let other = Box::leak(Box::new(RecoveryIssue::new()))
            .claim(funding.supply)
            .unwrap();
        assert!(pending.offer(&other).is_err());
        let abandoned = competing.offer(&other).unwrap();
        let spare = competing.into_storage().ok().unwrap();
        assert_eq!(core::ptr::from_mut(&mut *spare).addr(), address);
        let replacement = slot
            .prepare_recoverable(home.directory(), object, pages, granule, false, spare)
            .ok()
            .unwrap();
        assert!(replacement.offer(&other).is_err());
        other.withdraw(abandoned).unwrap();
        assert_ne!(replacement.offer(&other).unwrap().id(), abandoned.id());

        let mut consents = consents;
        consents[DELETE_POSITION] = recovery_delete
            .consent(offer, id, delete_permit, mode)
            .unwrap();
        assert_eq!(
            replacement.publish(&issuer, offer, consents, owner, mode),
            Err(Error::Scope)
        );
        assert_eq!(offer.receipt(), Ok(None));
        assert!(owner.resume().unwrap().is_none());

        // The original object has enough Root positions. Refuse the group
        // solely because the actual Pend supply is one record short.
        assert!(free >= RECOVERY_ROLE_COUNT);
        let mut reservations = std::vec::Vec::new();
        for _ in (RECOVERY_ROLE_COUNT - 1)..free {
            let mut reservation = None;
            funding.records.reserve(&mut reservation).unwrap();
            reservations.push(reservation.unwrap());
        }
        assert_eq!(
            funding.records.capacity().unwrap().free,
            RECOVERY_ROLE_COUNT - 1
        );
        assert_eq!(
            pending.publish(&issuer, offer, consents, owner, mode),
            Err(Error::Pend(crate::basis::pend::Error::Pool(
                crate::utils::allocator::treaty::pool::Error::Full
            )))
        );
        assert_eq!(offer.receipt(), Ok(None));
        assert!(owner.resume().unwrap().is_none());
        assert!(object.returned().unwrap().is_none());
        assert_eq!(slot.state.acquire(|s| s.phase()), Ok(Phase::Vacant));
        for (receiver, consent) in participants.iter().zip(consents) {
            assert_eq!(receiver.resume().unwrap().unwrap().id(), consent.id());
            assert!(receiver.read(consent.id()).is_err());
        }
        assert_eq!(
            funding.records.capacity().unwrap().free,
            RECOVERY_ROLE_COUNT - 1
        );
        for reservation in reservations {
            reservation.cancel().ok().unwrap();
        }
        assert_eq!(funding.records.capacity().unwrap().free, free);

        // All logical and physical material is now available. The actual
        // local executor is the only participant still one node short.
        // Reject the same complete group without consuming any owner.
        let refused = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    crate::utils::sync::local::supply::<{ RECOVERY_ROLE_COUNT + 7 }>();
                    pending.publish(&issuer, offer, consents, owner, mode)
                })
                .join()
                .unwrap()
        });
        assert_eq!(
            refused,
            Err(Error::Acquire(
                crate::utils::sync::treaty::TurnAcquireError::Capacity
            ))
        );
        assert_eq!(offer.receipt(), Ok(None));
        assert!(owner.resume().unwrap().is_none());
        assert!(object.returned().unwrap().is_none());
        assert_eq!(slot.state.acquire(|s| s.phase()), Ok(Phase::Vacant));
        assert_eq!(funding.records.capacity().unwrap().free, free);
        for (receiver, consent) in participants.iter().zip(consents) {
            assert_eq!(receiver.resume().unwrap().unwrap().id(), consent.id());
            assert!(receiver.read(consent.id()).is_err());
        }

        // Eighteen actual local nodes suffice for the direct owner, with
        // no enlarged stack and no split publication.
        let receipts = pending
            .publish(&issuer, offer, consents, owner, mode)
            .unwrap();
        assert_eq!(
            funding.records.capacity().unwrap().free,
            free - RECOVERY_ROLE_COUNT
        );
        let (flat, _original_delete) = owner.resume().unwrap().unwrap();
        let pending = pending
            .into_storage()
            .err()
            .expect("published constructor retains its receipt");
        let mut swapped = consents;
        swapped.swap(0, 1);
        assert!(
            pending
                .publish(&issuer, offer, swapped, owner, mode)
                .is_err()
        );
        assert!(
            pending
                .publish(&issuer, offer, consents, wrong_owner, mode)
                .is_err()
        );
        assert_eq!(flat.id(), id);
        assert_eq!(offer.receipt(), Ok(Some(receipts)));
        assert_eq!(flat.phase(), Ok(Phase::Living));
        assert_eq!(flat.inspect(PageOffset::new(0)), Ok(None));
        let (granted, revoker) = participants[0].read(receipts[0]).unwrap().unwrap();
        let (binding, _) = participants[1].read(receipts[1]).unwrap().unwrap();
        let history_position = DELETE_POSITION - 1;
        let (history, _) = participants[history_position]
            .read(receipts[history_position])
            .unwrap()
            .unwrap();
        let extent = PageRange::new(PageOffset::new(0), PageOffset::new(2)).unwrap();
        // Each grant is independently held. An empty source has no Span
        // or Slot, yet its permissions remain restricted to the original
        // window. None of these recipients may exercise DELETE.
        let outside = PageRange::new(PageOffset::new(1), PageOffset::new(3)).unwrap();
        let roles = [
            RecoveryRole::ContentAuthority { discard: false },
            RecoveryRole::RecoverySource,
            RecoveryRole::CurrentMaintain,
            RecoveryRole::CurrentRelease,
            RecoveryRole::SettlementMaintain,
            RecoveryRole::SettlementRelease,
            RecoveryRole::Select,
            RecoveryRole::CandidateHold,
            RecoveryRole::ContentHistory,
            RecoveryRole::Delete,
        ];
        for (i, receiver) in participants.iter().enumerate() {
            let (holder, _) = receiver.read(receipts[i]).unwrap().unwrap();
            let actual = offer.terms(i).unwrap().1.role();
            assert_eq!(actual, roles[i]);
            for required in roles
                .into_iter()
                .chain([RecoveryRole::ContentAuthority { discard: true }])
            {
                let expected =
                    if required == actual || (i == 0 && required == RecoveryRole::ContentHistory) {
                        Ok(())
                    } else {
                        Err(Error::Scope)
                    };
                assert_eq!(
                    flat.check_recovery_role(&holder, required, extent, mode),
                    expected
                );
            }
            assert_eq!(
                flat.check_recovery_role(&holder, actual, outside, mode),
                Err(Error::Scope)
            );
        }
        // The window can be narrower than the original Flat. A bound
        // source must keep that window and both independent grants.
        let (select, _) = participants[6].read(receipts[6]).unwrap().unwrap();
        let right = PageRange::new(PageOffset::new(1), PageOffset::new(2)).unwrap();
        let window = flat.recovery_window(right, binding, select, mode).unwrap();
        let length = metal::model::ByteLength::new;
        window.check_extent(length(4096)).unwrap();
        assert_eq!(window.coordinates().pages, right);
        assert_eq!(window.flat_id(), flat.id());
        assert!(matches!(
            window.check_extent(length(8192)),
            Err(Error::Scope)
        ));
        assert!(matches!(
            flat.recovery_window(right, select, binding, mode),
            Err(Error::Scope)
        ));
        assert!(matches!(
            flat.recovery_window(outside, binding, select, mode),
            Err(Error::Scope)
        ));
        revoker.revoke().unwrap();
        assert_eq!(
            flat.check_recovery_role(
                &granted,
                RecoveryRole::ContentAuthority { discard: false },
                extent,
                mode
            ),
            Err(Error::Pend(crate::basis::pend::Error::Revoked))
        );
        assert_eq!(
            flat.check_recovery_role(&binding, RecoveryRole::RecoverySource, extent, mode),
            Ok(())
        );
        assert_eq!(
            flat.check_recovery_role(&history, RecoveryRole::ContentHistory, extent, mode),
            Ok(())
        );
        assert_eq!(
            flat.check_recovery_role(
                &history,
                RecoveryRole::ContentAuthority { discard: false },
                extent,
                mode,
            ),
            Err(Error::Scope)
        );
        // Only the genuine constructor of an ordinary Flat can issue its roles.
        let other = Box::leak(Box::new(
            FlatStorage::new(Box::leak(Box::new(SlotStorage::<1>::new()))).unwrap(),
        ));
        let ordinary_home = Box::leak(Box::new(crate::basis::cage::CageStorage::new()))
            .create()
            .unwrap();
        let (_, ordinary, _) = other
            .publish_in(
                ordinary_home.directory(),
                Box::leak(Box::new(crate::basis::hold::FlatObjectSlot::new())),
                pages,
                granule,
                mode,
            )
            .unwrap();
        let ordinary_funding = crate::utils::allocator::fund_pend_pool();
        let recipient = Box::leak(Box::new(HoldingSlot::new()));
        let before = ordinary_funding.records.capacity().unwrap();
        assert!(matches!(
            ordinary.issue(
                &flat,
                RootSupply::new(ordinary_funding.supply, recipient),
                extent,
                FlatRight::Hold,
                mode
            ),
            Err(Error::Scope)
        ));
        assert_eq!(ordinary_funding.records.capacity().unwrap(), before);
        ordinary_funding.finish();

        home.begin_close().unwrap();
        for _ in 0..128 {
            home.advance_close(mode).unwrap();
            if object.returned().unwrap().is_some() {
                break;
            }
        }
        let returned = object
            .returned()
            .unwrap()
            .expect("original Cage returned its private Flat");
        assert!(matches!(
            flat.check_recovery_role(&binding, RecoveryRole::RecoverySource, extent, mode),
            Err(Error::Pend(crate::basis::pend::Error::Revoked))
        ));
        let (recovered, delete) = returned.take().unwrap().into_parts();
        assert_eq!(recovered.id(), flat.id());
        assert!(returned.retire(mode).is_err());
        recovered.begin_delete(delete, mode).unwrap();
        recovered.begin_delete(delete, mode).unwrap();
        assert_eq!(
            recovered.advance_retirement(delete, mode),
            Ok(crate::basis::hold::RetirementProgress::Retired)
        );
        let receipt = delete.receipt().unwrap().unwrap();
        assert_eq!(receipt.flat(), id);
        delete.acknowledge(receipt, mode).unwrap();
        for (receiver, receipt) in participants.iter().zip(receipts) {
            let (holding, _) = receiver.read(receipt).unwrap().unwrap();
            holding.release().unwrap();
            receiver.acknowledge(receipt).unwrap();
        }
        returned.retire(mode).unwrap();
        let mut cursor = crate::basis::pend::RecordCursor::default();
        let mut reclaimed = 0;
        for _ in 0..64 {
            match funding
                .supply
                .advance_detached_reclamation(&mut cursor, 64)
                .unwrap()
            {
                crate::basis::pend::RetirementProgress::Found(_) => reclaimed += 1,
                crate::basis::pend::RetirementProgress::More => {}
                crate::basis::pend::RetirementProgress::End => break,
            }
        }
        assert_eq!(reclaimed, RECOVERY_ROLE_COUNT);
        assert_eq!(funding.records.capacity().unwrap().free, free);
        let (later, _) = slot
            .create_private(pages, granule, owner, mode)
            .unwrap()
            .into_parts();
        assert_ne!(later.id(), flat.id());
        assert_eq!(recovered.begin_delete(delete, mode), Err(Error::Gone));
        assert_eq!(later.phase(), Ok(Phase::Living));
        // The original resource and its DELETE receiver have both been reused.
        // Replay needs only constructor and issuer history, even after revocation.
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    crate::utils::sync::local::supply::<2>();
                    assert_eq!(
                        pending.publish(&issuer, offer, consents, owner, mode),
                        Ok(receipts)
                    );
                })
                .join()
                .unwrap();
        });
        assert_eq!(owner.resume().unwrap().unwrap().0.id(), later.id());
        issuer.acknowledge(offer, receipts).unwrap();
        assert!(
            pending
                .publish(&issuer, offer, consents, owner, mode)
                .is_err()
        );
        assert_eq!(flat.phase(), Err(Error::Gone));
        assert_eq!(
            later.check_recovery_role(&binding, RecoveryRole::RecoverySource, extent, mode),
            Err(Error::Scope)
        );
        funding.finish();
    })
    .join()
    .unwrap();
}

#[test]
fn a_short_original_root_preserves_the_entire_private_group() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
        let mode = TurnMode::Fast;
        let slot = Box::leak(Box::new(
            FlatStorage::new(Box::leak(Box::new(SlotStorage::<1>::new()))).unwrap(),
        ));
        let (home, object) = FlatStorage::recovery_home::<{ RECOVERY_ROLE_COUNT - 1 }>();
        let storage = Box::leak(Box::new(ContentStorage::<1>::new()));
        let address = core::ptr::from_mut(&mut *storage).addr();
        let construction = slot
            .prepare_recoverable(
                home.directory(),
                object,
                PageCount::new(1),
                PageSize::new(4096).unwrap(),
                false,
                storage,
            )
            .ok()
            .unwrap();
        let funding = crate::utils::allocator::fund_pend_pool();
        let issuer = Box::leak(Box::new(RecoveryIssue::new()))
            .claim(funding.supply)
            .unwrap();
        let free = funding.records.capacity().unwrap().free;
        let offer = construction.offer(&issuer).unwrap();
        let retirement =
            FlatRetirement::with_recovery(Box::leak(Box::new(RecoveryReceiver::new()))).unwrap();
        let retirement = Box::leak(Box::new(retirement));
        let delete = retirement.delete_receiver().unwrap();
        let receivers: [_; DELETE_POSITION] = core::array::from_fn(|_| {
            Box::leak(Box::new(RecoveryReceiver::new()))
                .claim()
                .unwrap()
        });
        let accepted = core::array::from_fn(|index| {
            let (flat, permit) = offer.terms(index).unwrap();
            if index == DELETE_POSITION {
                delete.consent(offer, flat, permit, mode).unwrap()
            } else {
                receivers[index]
                    .consent(offer, index, flat, permit, mode)
                    .unwrap()
            }
        });
        assert!(matches!(
            construction.publish(&issuer, offer, accepted, retirement, mode),
            Err(Error::Cage(crate::basis::cage::Error::Pend(
                crate::basis::pend::Error::Capacity
            )))
        ));
        assert_eq!(offer.receipt(), Ok(None));
        assert!(retirement.resume().unwrap().is_none());
        assert!(object.returned().unwrap().is_none());
        assert_eq!(slot.state.acquire(|s| s.phase()), Ok(Phase::Vacant));
        for (receiver, consent) in receivers.iter().zip(accepted) {
            assert_eq!(receiver.resume().unwrap().unwrap().id(), consent.id());
            assert!(receiver.read(consent.id()).is_err());
            receiver.withdraw(consent).unwrap();
        }
        delete.withdraw(accepted[DELETE_POSITION]).unwrap();
        issuer.withdraw(offer).unwrap();
        assert_eq!(
            core::ptr::from_mut(construction.into_storage().ok().unwrap()).addr(),
            address
        );
        assert_eq!(funding.records.capacity().unwrap().free, free);
        funding.finish();
    })
    .join()
    .unwrap();
}

#[test]
fn consent_checks_the_proposed_flat_and_extent_before_first_publication() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<{ RECOVERY_ROLE_COUNT + 9 }>();
        let storage = || -> &'static FlatStorage {
            Box::leak(Box::new(
                FlatStorage::new(Box::leak(Box::new(SlotStorage::<1>::new()))).unwrap(),
            ))
        };
        let slot = storage();
        let (home, object) = FlatStorage::recovery_home::<RECOVERY_ROLE_COUNT>();
        let prepare = |at: &'static FlatStorage, pages, discard| {
            at.prepare_recoverable(
                home.directory(),
                object,
                PageCount::new(pages),
                PageSize::new(4096).unwrap(),
                discard,
                Box::leak(Box::new(ContentStorage::<1>::new())),
            )
            .ok()
            .unwrap()
        };
        let funding = crate::utils::allocator::fund_pend_pool();
        let issuer = Box::leak(Box::new(RecoveryIssue::new()))
            .claim(funding.supply)
            .unwrap();
        let receiver = Box::leak(Box::new(RecoveryReceiver::new()))
            .claim()
            .unwrap();
        let original = prepare(slot, 2, false);
        let offer = original.offer(&issuer).unwrap();
        let (id, permit) = offer.terms(0).unwrap();
        let consent = |terms| receiver.consent(offer, 0, id, terms, TurnMode::Fast);

        // Private proposals can agree on the next generation and disagree
        // on the pages. No published Flat exists to supply the missing term.
        let shorter = prepare(slot, 1, false);
        assert_eq!(shorter.id(), id);
        let foreign = prepare(storage(), 2, false);
        assert_ne!(foreign.id(), id);
        for other in [shorter, foreign, prepare(slot, 2, true)] {
            let wrong = other.terms()[0];
            assert!(matches!(
                consent(wrong),
                Err(crate::basis::pend::Error::Receiver)
            ));
            assert!(receiver.resume().unwrap().is_none());
        }
        // Terms identify the proposed grant. The offer, not the permit,
        // identifies which private constructor may publish it.
        assert_eq!(prepare(slot, 2, false).terms()[0], permit);
        let accepted = consent(permit).unwrap();
        receiver.withdraw(accepted).unwrap();
        issuer.withdraw(offer).unwrap();
        funding.finish();
    })
    .join()
    .unwrap();
}
