//! Settling an exact Select holding and a closing Flat before address reuse.
use super::*;
use limen_server::basis::cage::{CageStorage, ObjectRoots, ObjectSlot};
use limen_server::basis::mapping::{Error as NestError, SpanPhase};
use limen_server::cross::custody::internal::{Custody, settle_flat_recovery_source};

struct Funding {
    home: CageStorage,
    object: MaybeUninit<ObjectSlot<hold::RecoverableObject>>,
    roots: ObjectRoots<RECOVERY_ROLE_COUNT>,
    issue: RecoveryIssue,
    roles: [RecoveryReceiver; ROLES],
    target: RecoveryReceiver,
    retire: MaybeUninit<FlatRetirement>,
    content: ContentStorage<1>,
    slots: SlotStorage<1>,
    flat: MaybeUninit<FlatStorage>,
}
impl Funding {
    const fn new() -> Self {
        Self {
            home: CageStorage::new(),
            object: MaybeUninit::uninit(),
            roots: ObjectRoots::new(),
            issue: RecoveryIssue::new(),
            roles: [const { RecoveryReceiver::new() }; ROLES],
            target: RecoveryReceiver::new(),
            retire: MaybeUninit::uninit(),
            content: ContentStorage::new(),
            slots: SlotStorage::new(),
            flat: MaybeUninit::uninit(),
        }
    }
}

#[inline(never)]
pub(super) fn closures(
    owner: &mut Custody<'_, '_>,
    address: u64,
    supply: &'static PendPool<hold::RecoveryPermit>,
    reserve_supply: &'static PendPool<NestReserve>,
) {
    static mut FUNDING: [Funding; 3] = [const { Funding::new() }; 3];
    static RESERVE: HoldingSlot<NestReserve> = HoldingSlot::new();
    let range = range(address, address + PAGE);
    let (grant, _) = owner
        .reserve_issuer()
        .issue_reserve(
            RootSupply::new(reserve_supply, &RESERVE),
            limen_server::basis::nest::logical_range(range),
            Fast,
        )
        .unwrap();
    let mut previous = None;
    for (i, fund) in unsafe { &mut *(&raw mut FUNDING) }.iter_mut().enumerate() {
        let slot = fund.flat.write(FlatStorage::new(&mut fund.slots).unwrap());
        let pages = PageCount::new(1);
        let home = fund.home.create().unwrap();
        let object = fund.object.write(ObjectSlot::with_roots(&mut fund.roots));
        let construct = slot
            .prepare_recoverable(
                home.directory(),
                object,
                pages,
                PageSize::new(PAGE).unwrap(),
                false,
                &mut fund.content,
            )
            .map_err(|(e, _)| e)
            .unwrap();
        let founding = fund.issue.claim(supply).unwrap();
        let offer = construct.offer(&founding).unwrap();
        let retire = FlatRetirement::with_recovery(&fund.target).unwrap();
        let retire = fund.retire.write(retire);
        let delete = retire.delete_receiver().unwrap();
        let receivers = fund.roles.each_ref().map(|r| r.claim().unwrap());
        let consents = core::array::from_fn(|idx| {
            let (flat, terms) = offer.terms(idx).unwrap();
            if idx == ROLES {
                delete.consent(offer, flat, terms, Fast).unwrap()
            } else {
                receivers[idx]
                    .consent(offer, idx, flat, terms, Fast)
                    .unwrap()
            }
        });
        let ids = construct
            .publish(&founding, offer, consents, retire, Fast)
            .unwrap();
        let (flat, retirement) = retire.resume().unwrap().unwrap();
        assert_eq!(
            retirement.receiver().observe(),
            Ok(None),
            "empty recovery Flat {i} began with a disposition"
        );
        founding.acknowledge(offer, ids).unwrap();
        let roles: [RecoveryHolding; ROLES] =
            core::array::from_fn(|idx| receivers[idx].read(ids[idx]).unwrap().unwrap().0);
        let selection = flat
            .recovery_window(
                PageOffset::new(0)
                    .range(limen_treaty::model::PageCount::new(pages.get()))
                    .unwrap(),
                roles[1],
                roles[6],
                Fast,
            )
            .unwrap();
        let span = owner
            .reserve_recoverable_span(
                limen_server::basis::nest::logical_range(range),
                grant,
                &selection,
                Rights::READ,
                Fast,
            )
            .unwrap();
        if let Some(previous) = previous {
            assert_ne!(span, previous);
            assert_eq!(
                owner.settle_recovery_source(previous, Fast),
                Err(NestError::Gone)
            );
            assert_eq!(
                settle_flat_recovery_source(&flat, previous, Fast),
                Err(NestError::Gone)
            );
            assert_eq!(flat.recovery_span(), Ok(Some(span)));
        }
        previous = Some(span);
        assert_eq!(
            settle_flat_recovery_source(&flat, span, Fast),
            Err(NestError::Busy)
        );
        let mut revoked = None;
        if i == 2 {
            let (_, revoker) = receivers[1].read(ids[1]).unwrap().unwrap();
            let sweep = revoker.begin_revoke().unwrap();
            assert!((0..16).any(|_| sweep.advance(Fast).unwrap() == pend::SweepProgress::AwaitUse));
            assert!((0..16).any(|_| {
                owner
                    .nest()
                    .locate(owner.id())
                    .advance_revoke(&sweep, Fast)
                    .unwrap()
                    == limen_server::basis::mapping::RevocationProgress::Discovered
            }));
            roles[1].release().unwrap();
            assert_eq!(
                receivers[1].acknowledge(ids[1]),
                Err(pend::Error::References)
            );
            revoked = Some(sweep);
        } else if i == 0 {
            roles[6].release().unwrap();
            assert_eq!(
                receivers[6].acknowledge(ids[6]),
                Err(pend::Error::References)
            );
        } else {
            flat.begin_delete(retirement, Fast).unwrap();
            assert_eq!(
                flat.advance_retirement(retirement, Fast),
                Err(hold::Error::Conflict)
            );
        }
        assert_eq!(flat.recovery_span(), Ok(Some(span)));
        if i == 1 {
            owner.settle_recovery_source(span, Fast).unwrap();
        } else {
            settle_flat_recovery_source(&flat, span, Fast).unwrap();
        }
        assert_eq!(
            settle_flat_recovery_source(&flat, span, Fast),
            Err(NestError::Gone)
        );
        assert_eq!(
            owner.settle_recovery_source(span, Fast),
            Err(NestError::Gone)
        );
        if let Some(sweep) = revoked {
            assert!((0..16).any(|_| sweep.advance(Fast).unwrap() == pend::SweepProgress::Settled));
        }
        assert_eq!(flat.recovery_span(), Ok(None));
        assert_eq!(
            owner.nest().observe_span(span).unwrap().phase,
            SpanPhase::Open
        );
        flat.begin_delete(retirement, Fast).unwrap();
        assert_eq!(
            flat.advance_retirement(retirement, Fast),
            Ok(hold::RetirementProgress::Retired)
        );
        retirement
            .acknowledge(retirement.receipt().unwrap().unwrap(), Fast)
            .unwrap();
        for (idx, role) in roles.into_iter().enumerate() {
            if !matches!((i, idx), (0, 6) | (2, 1)) {
                role.release().unwrap();
            }
            receivers[idx].acknowledge(ids[idx]).unwrap();
        }
        owner.nest().begin_release_span(span).unwrap();
        owner.finish_release_span(span).unwrap();
        assert_eq!(issue_supply::drain(supply), RECOVERY_ROLE_COUNT);
    }
    grant.release().unwrap();
    reserve_authority::root(owner, reserve_supply, grant.pend_id())
        .reclaim(Fast)
        .unwrap();
    write(
        "PASS recoverable-source select-release=1 flat-close=1 original-roles=1 reservation-retained=1 source-sweep=1 reverse-discovery=1\n",
    );
}
