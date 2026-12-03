//! Original request history, exclusive takeover, private preparation and first delivery.

use super::{dispatch, execution, finish};
use limen_server::{
    basis::{
        cage::{self, CageOwner, CageStorage, CageTarget, CloseProgress},
        unit::{
            End, Origin, UnitRights,
            first_issue::{IssueError, UnitGrant, UnitGrantRoot, UnitIssues},
        },
    },
    cross::execution::{
        self as handoff, Error,
        creation::{
            self, CreateInput, CreateSlot, CreateStatus, Creation, KernelStart, PreparedUnit,
        },
    },
    metal::{processor::treaty::ProcessorId, sync::treaty::TurnMode::Slow},
};

static SLOT: CreateSlot = CreateSlot::new();
static FRESH: CageStorage = CageStorage::new();
static EXISTING: CageStorage = CageStorage::new();
static RECEIVER: CageStorage = CageStorage::new();
static SUBMIT_ROOT: UnitGrantRoot = UnitGrantRoot::new();
static STOP_ROOT: UnitGrantRoot = UnitGrantRoot::new();
static ENTRY: KernelStart = KernelStart::new(|_| 21);
static OTHER: KernelStart = KernelStart::new(|_| 22);

fn prepared(request: CreateInput) -> PreparedUnit {
    let key = SLOT.key().unwrap();
    let Creation::Prepared(token) = (unsafe { creation::prepare_unit(key, request) }).unwrap()
    else {
        panic!("new request must obtain one processing credential");
    };
    token
}

fn close(owner: &CageOwner) {
    owner.begin_close().unwrap();
    for _ in 0..32 {
        if owner.advance_close(Slow).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("fixture Cage retained an unexpected obligation");
}

pub(super) fn check(processor: ProcessorId) {
    let input = direct(processor);
    reject_preparation(&input);
    recover(&input);
    publish_fresh(&input);
    reject_closed(&input);
    first_issue(CreateInput {
        cage: None,
        ..input
    });
    ended_creator();
}

fn reject_preparation(input: &CreateInput) {
    let owner = FRESH.create().unwrap();
    // Both construction protocols must return the reserved Unit and stack
    // when the same Fresh source rejects preparation.
    for _ in 0..5 {
        assert!(matches!(
            unsafe {
                handoff::create_bound(input.units, |_| 21, None, CageTarget::Fresh(&FRESH), None)
            },
            Err(Error::Cage(cage::Error::Installed))
        ));
        let key = SLOT.key().unwrap();
        assert!(matches!(key.recall(), Ok(CreateStatus::Vacant)));
        assert!(matches!(key.take_over(), Err(Error::State)));
        assert_eq!(key.acknowledge(), Err(Error::State));
        assert!(matches!(
            unsafe { creation::prepare_unit(key, *input) },
            Err(Error::Cage(cage::Error::Installed))
        ));
        assert!(matches!(key.recall(), Ok(CreateStatus::Cancelled)));
        assert!(matches!(
            unsafe { creation::prepare_unit(key, *input) },
            Err(Error::Gone)
        ));
        assert!(matches!(
            unsafe {
                creation::prepare_unit(
                    key,
                    CreateInput {
                        entry: &OTHER,
                        ..*input
                    },
                )
            },
            Err(Error::State)
        ));
        key.cancel_pending().unwrap();
        key.acknowledge().unwrap();
        assert!(matches!(key.recall(), Err(Error::Gone)));
    }
    close(&owner);
}

fn direct(processor: ProcessorId) -> CreateInput {
    CreateInput {
        units: &execution().units,
        processor,
        entry: &ENTRY,
        origin: Origin::default(),
        cage: Some(CageTarget::Fresh(&FRESH)),
        memory: None,
        issues: None,
        supervisor_permit: None,
    }
}

fn recover(input: &CreateInput) {
    let input = *input;
    let key = SLOT.key().unwrap();
    let original = prepared(input);
    assert_eq!(key.acknowledge(), Err(Error::State));
    assert!(FRESH.create().is_err());
    assert!(matches!(
        unsafe { creation::prepare_unit(key, input) },
        Ok(Creation::InProgress)
    ));
    assert!(matches!(
        unsafe {
            creation::prepare_unit(
                key,
                CreateInput {
                    entry: &OTHER,
                    ..input
                },
            )
        },
        Err(Error::State)
    ));
    let recovered = key.take_over().unwrap();
    assert!(matches!(
        creation::publish_unit(original),
        Err((Error::Gone, _))
    ));
    creation::cancel_unit(recovered)
        .map_err(|(e, _)| e)
        .unwrap();
    assert!(matches!(key.recall(), Ok(CreateStatus::Cancelled)));
    assert!(matches!(
        unsafe { creation::prepare_unit(key, input) },
        Err(Error::Gone)
    ));
    key.acknowledge().unwrap();
    assert!(matches!(key.recall(), Err(Error::Gone)));

    // Repeated full prepare/cancel on the same physical supplies cannot
    // progressively consume stacks, Unit slots or Fresh generations in use.
    for _ in 0..5 {
        let token = prepared(input);
        let key = SLOT.key().unwrap();
        key.cancel_pending().unwrap();
        assert!(matches!(
            creation::publish_unit(token),
            Err((Error::Gone, _))
        ));
        key.acknowledge().unwrap();
    }
}
fn publish_fresh(input: &CreateInput) {
    let input = *input;
    let resident = execution();
    let units = input.units;
    let key = SLOT.key().unwrap();
    let receipt = creation::publish_unit(prepared(input))
        .map_err(|(e, _)| e)
        .unwrap();
    let child = receipt.unit;
    let owner = receipt.fresh_cage.unwrap();
    assert!(units.cage(child).unwrap() == Some(owner.reference()));
    handoff::submit(units, &resident.room, child).unwrap();
    finish(child, dispatch(child), 21);
    assert_eq!(units.reap(child), Ok(End::Returned { value: 21 }));
    close(&owner);
    let Creation::Published(original) = (unsafe { creation::prepare_unit(key, input) }).unwrap()
    else {
        panic!("the reaped child did not retain its creation receipt");
    };
    assert_eq!(original.unit, child);
    assert!(original.fresh_cage.unwrap().reference() == owner.reference());
    key.acknowledge().unwrap();
}
fn reject_closed(input: &CreateInput) {
    let input = *input;
    let owner = EXISTING.create().unwrap();
    let input = CreateInput {
        cage: Some(CageTarget::Existing(owner.reference())),
        ..input
    };
    let key = SLOT.key().unwrap();
    let token = prepared(input);
    owner.begin_close().unwrap();
    let Err((Error::Cage(cage::Error::Shutting), token)) = creation::publish_unit(token) else {
        panic!("an Existing Cage closed before publication");
    };
    assert!(matches!(key.recall(), Ok(CreateStatus::InProgress)));
    creation::cancel_unit(token).map_err(|(e, _)| e).unwrap();
    key.acknowledge().unwrap();
    close(&owner);
}

fn first_issue(input: CreateInput) {
    let owner = RECEIVER.create().unwrap();
    let submit = owner.reserve().unwrap();
    let stop = owner.reserve().unwrap();
    let (grant, failed_offer) =
        UnitGrant::revocable(&SUBMIT_ROOT, &owner, submit, UnitRights::SUBMIT).unwrap();
    assert!(matches!(
        failed_offer.take(),
        Err(IssueError::ReceiptUnavailable)
    ));
    let group = UnitIssues::new([
        grant,
        UnitGrant::new(&STOP_ROOT, &owner, stop, UnitRights::STOP).unwrap(),
    ])
    .unwrap();
    let key = SLOT.key().unwrap();
    let token = prepared(CreateInput {
        issues: Some(group),
        ..input
    });
    owner.receipts().cancel(stop).unwrap();
    let Err((Error::Issue(_), token)) = creation::publish_unit(token) else {
        panic!("a cancelled last receiver must reject the entire issue");
    };
    assert!(owner.receipts().result(submit).unwrap().is_none());
    creation::cancel_unit(token).map_err(|(e, _)| e).unwrap();
    key.acknowledge().unwrap();
    owner.receipts().forget(stop).unwrap();
    let stop = owner.reserve().unwrap();
    let (grant, published_offer) =
        UnitGrant::revocable(&SUBMIT_ROOT, &owner, submit, UnitRights::SUBMIT).unwrap();
    let group = UnitIssues::new([
        grant,
        UnitGrant::new(&STOP_ROOT, &owner, stop, UnitRights::STOP).unwrap(),
    ])
    .unwrap();
    let input = CreateInput {
        issues: Some(group),
        ..input
    };
    let key = SLOT.key().unwrap();
    let receipt = creation::publish_unit(prepared(input))
        .map_err(|(e, _)| e)
        .unwrap();
    let handles = (
        owner.receipts().result(submit).unwrap().unwrap(),
        owner.receipts().result(stop).unwrap().unwrap(),
    );
    assert_ne!(handles.0, handles.1);
    key.acknowledge().unwrap();
    assert_eq!(owner.receipts().result(submit), Ok(Some(handles.0)));
    assert_eq!(owner.receipts().result(stop), Ok(Some(handles.1)));
    // Same original root, receiver and rights. Only the offer whose creation
    // published owns this endpoint, and its revocation leaves STOP usable.
    assert!(matches!(
        failed_offer.take(),
        Err(IssueError::ReceiptUnavailable)
    ));
    published_offer.take().unwrap().revoke().unwrap();
    assert!(matches!(
        published_offer.take(),
        Err(IssueError::ReceiptUnavailable)
    ));
    let source = limen_server::cross::cage::CageSource::from_owner(&owner);
    assert_eq!(
        handoff::submit_with_permit(input.units, &execution().room, (source, handles.0), Slow),
        Err(Error::Source(limen_server::cross::cage::SourceError::Pend(
            limen_server::basis::pend::Error::Revoked
        )))
    );
    assert_eq!(
        handoff::stop_with_permit(input.units, &execution().room, (source, handles.1), Slow),
        Ok(handoff::Stop::Selected)
    );
    handoff::finish_end(input.units, &execution().room, receipt.unit).unwrap();
    assert_eq!(input.units.reap(receipt.unit), Ok(End::Cancelled));
    owner.receipts().forget(submit).unwrap();
    owner.receipts().forget(stop).unwrap();
    close(&owner);
}

fn prepare_and_return(current: &mut handoff::Current) -> u64 {
    let key = SLOT.key().unwrap();
    let input = direct(ProcessorId::new(current.processor()));
    let permits = creation::CreatePermits {
        supervisor: None,
        cage: None,
        context: None,
    };
    assert!(matches!(
        unsafe { current.prepare_delegated_child(key, input, permits) },
        Ok(Creation::Prepared(_))
    ));
    38
}

fn ended_creator() {
    let resident = execution();
    let units = &resident.units;
    let creator = unsafe { handoff::create(units, prepare_and_return) }.unwrap();
    handoff::submit(units, &resident.room, creator).unwrap();
    let occupancy = dispatch(creator);
    let key = SLOT.key().unwrap();
    let token = key.take_over().unwrap();
    // The returning creator has already crossed BeginEnd. No owner can
    // publish this preparation even on a different processor or continuation.
    let Err((Error::UnitNotLive, token)) = creation::publish_unit(token) else {
        panic!("creator exited with a private preparation");
    };
    assert_eq!(units.member(creator), Ok(None));
    finish(creator, occupancy, 38);
    assert_eq!(units.reap(creator), Ok(End::Returned { value: 38 }));
    assert!(matches!(
        creation::publish_unit(token),
        Err((Error::Gone, _))
    ));
    key.cancel_pending().unwrap();
    key.acknowledge().unwrap();
    close(&FRESH.create().unwrap());
}
