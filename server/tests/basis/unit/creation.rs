//! Original request history, exclusive takeover, private preparation and first delivery.

use super::{dispatch, execution, finish};
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::ending;
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::founding::{
    self as creation, CreateInput, CreateKey, CreateReceipt, CreateSlot, CreateStatus, Creation,
    KernelStart, PreparedUnit,
};
use limen_server::cross::occupancy::stop as execution_stop;
use {
    limen_server::{
        basis::{
            cage::{self, CageOwner, CageStorage, CageTarget, CloseProgress, LocalHandle},
            unit::{
                End, Origin, UnitRights,
                founding::{
                    IssueError, UnitGrant, UnitIssues, UnitReceivers, UnitRevocationReceipt,
                    UnitRevocationSlot,
                },
            },
        },
        utils::sync::treaty::TurnMode::Slow,
    },
    metal::{boot::treaty::write, processor::treaty::ProcessorId},
};

static OBJECT: limen_server::basis::cage::ObjectSlot<limen_server::basis::unit::UnitCustody> =
    limen_server::basis::cage::ObjectSlot::new();
static SLOT: CreateSlot = CreateSlot::new();
static OTHER_SLOT: CreateSlot = CreateSlot::new();
static FRESH: CageStorage = CageStorage::new();
static EXISTING: CageStorage = CageStorage::new();
static RECEIVER: CageStorage = CageStorage::new();
static STOP_RECEIVER: CageStorage = CageStorage::new();
static SUBMIT_REVOCATION: UnitRevocationSlot = UnitRevocationSlot::new();
static STOP_REVOCATION: UnitRevocationSlot = UnitRevocationSlot::new();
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
    first_issue(&input);
    write("PASS unit founding group returned to dispatcher\n");
    ended_creator();
    super::trace_stack("ended creator returned");
}

fn reject_preparation(input: &CreateInput) {
    let owner = FRESH.create().unwrap();
    // Both construction protocols must return the reserved Unit and stack
    // when the same Fresh source rejects preparation.
    for _ in 0..5 {
        assert!(matches!(
            unsafe {
                limen_server::cross::founding::create_bound(
                    input.units,
                    |_| 21,
                    None,
                    CageTarget::Fresh(&FRESH),
                    None,
                )
            },
            Err(FoundingError::Cage(cage::Error::Installed))
        ));
        let key = SLOT.key().unwrap();
        assert!(matches!(key.recall(), Ok(CreateStatus::Vacant)));
        assert!(matches!(key.take_over(), Err(FoundingError::State)));
        assert_eq!(key.acknowledge(), Err(FoundingError::State));
        assert!(matches!(
            unsafe { creation::prepare_unit(key, *input) },
            Err(FoundingError::Cage(cage::Error::Installed))
        ));
        assert!(matches!(key.recall(), Ok(CreateStatus::Cancelled)));
        assert!(matches!(
            unsafe { creation::prepare_unit(key, *input) },
            Err(FoundingError::Gone)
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
            Err(FoundingError::State)
        ));
        key.cancel_pending().unwrap();
        key.acknowledge().unwrap();
        assert!(matches!(key.recall(), Err(FoundingError::Gone)));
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
    assert_eq!(key.acknowledge(), Err(FoundingError::State));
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
        Err(FoundingError::State)
    ));
    let recovered = key.take_over().unwrap();
    assert!(matches!(
        creation::publish_unit(original),
        Err((FoundingError::Gone, _))
    ));
    creation::cancel_unit(recovered)
        .map_err(|(e, _)| e)
        .unwrap();
    assert!(matches!(key.recall(), Ok(CreateStatus::Cancelled)));
    assert!(matches!(
        unsafe { creation::prepare_unit(key, input) },
        Err(FoundingError::Gone)
    ));
    key.acknowledge().unwrap();
    assert!(matches!(key.recall(), Err(FoundingError::Gone)));

    // Repeated full prepare/cancel returns stacks and reusable Unit slots.
    // Each successful Unit reservation still consumes its private generation.
    for _ in 0..5 {
        let token = prepared(input);
        let key = SLOT.key().unwrap();
        key.cancel_pending().unwrap();
        assert!(matches!(
            creation::publish_unit(token),
            Err((FoundingError::Gone, _))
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
    let fresh = receipt.fresh_cage.unwrap();
    assert_eq!(units.cage(child).unwrap().unwrap().id(), fresh);
    assert!(matches!(
        OTHER_SLOT.take_fresh_cage(key),
        Err(FoundingError::Gone)
    ));
    admission::submit(units, &resident.room, child).unwrap();
    finish(child, dispatch(child), 21);
    assert_eq!(units.reap(child), Ok(End::Returned { value: 21 }));
    let Creation::Published(original) = (unsafe { creation::prepare_unit(key, input) }).unwrap()
    else {
        panic!("the reaped child did not retain its creation receipt");
    };
    assert_eq!(original.unit, child);
    assert_eq!(original, receipt);
    assert!(matches!(key.recall(), Ok(CreateStatus::Published(copy)) if copy == receipt));
    key.acknowledge().unwrap();
    let next = SLOT.key().unwrap();
    assert!(SLOT.take_fresh_cage(next).unwrap().is_none());
    assert!(matches!(
        unsafe { creation::prepare_unit(next, input) },
        Err(FoundingError::Capacity)
    ));
    assert!(matches!(next.recall(), Ok(CreateStatus::Vacant)));
    let independent = prepared(CreateInput {
        cage: None,
        ..input
    });
    creation::cancel_unit(independent)
        .map_err(|(error, _)| error)
        .unwrap();
    next.acknowledge().unwrap();
    let next = SLOT.key().unwrap();
    let owner = SLOT.take_fresh_cage(key).unwrap().unwrap();
    assert_eq!(owner.reference().id(), fresh);
    assert!(SLOT.take_fresh_cage(key).unwrap().is_none());
    close(&owner);
    let token = prepared(input);
    creation::cancel_unit(token)
        .map_err(|(error, _)| error)
        .unwrap();
    next.acknowledge().unwrap();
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
    let Err((FoundingError::Cage(cage::Error::Shutting), token)) = creation::publish_unit(token)
    else {
        panic!("an Existing Cage closed before publication");
    };
    assert!(matches!(key.recall(), Ok(CreateStatus::InProgress)));
    creation::cancel_unit(token).map_err(|(e, _)| e).unwrap();
    key.acknowledge().unwrap();
    close(&owner);
}

#[inline(never)]
fn first_issue(input: &CreateInput) {
    let owner = RECEIVER.create().unwrap();
    let stop_owner = STOP_RECEIVER.create().unwrap();
    let (submit, other, stop, failed_offer) = reject_group(input, &owner, &stop_owner);
    let published = publish_group(input, &owner, &stop_owner, submit, other, stop);
    exercise_group(input.units, &owner, &stop_owner, published, failed_offer);
}

#[inline(never)]
fn reject_group(
    input: &CreateInput,
    owner: &CageOwner,
    stop_owner: &CageOwner,
) -> (
    UnitReceivers,
    UnitGrant,
    UnitReceivers,
    UnitRevocationReceipt,
) {
    let supply = super::unit_material::supply();
    let submit = UnitReceivers::reserve(owner, &[UnitRights::SUBMIT, UnitRights::SUBMIT]).unwrap();
    let stop = UnitReceivers::reserve(stop_owner, &[UnitRights::STOP]).unwrap();
    let (grant, failed_offer) = UnitGrant::revocable(&SUBMIT_REVOCATION, owner, submit, 0).unwrap();
    let other = UnitGrant::new(owner, submit, 1).unwrap();
    let stop_grant = UnitGrant::new(stop_owner, stop, 0).unwrap();
    assert!(matches!(
        UnitIssues::supervised(stop_owner, &OBJECT, supply, [grant, stop_grant]),
        Err(IssueError::Incomplete)
    ));
    assert!(matches!(
        failed_offer.take(),
        Err(IssueError::ReceiptUnavailable)
    ));
    assert!(matches!(
        UnitIssues::supervised(owner, &OBJECT, supply, [grant, other, stop_grant]),
        Err(IssueError::IndependentStop)
    ));
    let (revocable_stop, _) = UnitGrant::revocable(&STOP_REVOCATION, stop_owner, stop, 0).unwrap();
    assert!(matches!(
        UnitIssues::supervised(stop_owner, &OBJECT, supply, [grant, other, revocable_stop]),
        Err(IssueError::IndependentStop)
    ));
    let group =
        UnitIssues::supervised(stop_owner, &OBJECT, supply, [grant, other, stop_grant]).unwrap();
    reject_closed_binding(input, group, owner, submit, stop_owner, stop);
    let key = SLOT.key().unwrap();
    let token = prepared(CreateInput {
        issues: Some(group),
        cage: None,
        ..*input
    });
    let token = reject_short_supply(token, owner, submit, stop_owner, stop);
    stop_owner.receipts().cancel(stop.receipt()).unwrap();
    let Err((FoundingError::Issue(_), token)) = creation::publish_unit(token) else {
        panic!("a cancelled last receiver must reject the entire issue");
    };
    assert_eq!(owner.receipts().initial_result(submit.receipt()), Ok(None));
    creation::cancel_unit(token).map_err(|(e, _)| e).unwrap();
    key.acknowledge().unwrap();
    stop_owner.receipts().forget(stop.receipt()).unwrap();
    let old_stop = stop.receipt();
    let stop = UnitReceivers::reserve(stop_owner, &[UnitRights::STOP]).unwrap();
    assert_eq!(
        stop_owner.receipts().initial_result(old_stop),
        Err(cage::Error::StaleReceive)
    );
    write("PASS unit founding group refused without partial publication\n");
    (submit, other, stop, failed_offer)
}

// Reach the fallible resource callback with a valid first-issue group.
// Closing its independent binding target must return the same preparation
// without spending that group's Pend supply or publishing either receipt.
#[inline(never)]
fn reject_closed_binding(
    input: &CreateInput,
    group: UnitIssues,
    owner: &CageOwner,
    submit: UnitReceivers,
    stop_owner: &CageOwner,
    stop: UnitReceivers,
) {
    let binding = EXISTING.create().unwrap();
    let key = SLOT.key().unwrap();
    let token = prepared(CreateInput {
        issues: Some(group),
        cage: Some(CageTarget::Existing(binding.reference())),
        ..*input
    });
    let records = super::unit_material::records();
    let free = records.capacity().unwrap().free;
    assert!(free >= 3);
    binding.begin_close().unwrap();
    let Err((FoundingError::Cage(cage::Error::Shutting), token)) = creation::publish_unit(token)
    else {
        panic!("closed binding must return the original prepared group");
    };
    assert!(matches!(key.recall(), Ok(CreateStatus::InProgress)));
    assert_eq!(records.capacity().unwrap().free, free);
    assert_eq!(owner.receipts().initial_result(submit.receipt()), Ok(None));
    assert_eq!(
        stop_owner.receipts().initial_result(stop.receipt()),
        Ok(None)
    );
    creation::cancel_unit(token).map_err(|(e, _)| e).unwrap();
    key.acknowledge().unwrap();
    close(&binding);
}

struct IssuedGroup {
    key: CreateKey,
    receipt: CreateReceipt,
    submit: LocalHandle,
    stop: LocalHandle,
    revocation: UnitRevocationReceipt,
}

#[inline(never)]
fn publish_group(
    input: &CreateInput,
    owner: &CageOwner,
    stop_owner: &CageOwner,
    submit: UnitReceivers,
    other: UnitGrant,
    stop: UnitReceivers,
) -> IssuedGroup {
    let supply = super::unit_material::supply();
    let (grant, published_offer) =
        UnitGrant::revocable(&SUBMIT_REVOCATION, owner, submit, 0).unwrap();
    let group = UnitIssues::supervised(
        stop_owner,
        &OBJECT,
        supply,
        [grant, other, UnitGrant::new(stop_owner, stop, 0).unwrap()],
    )
    .unwrap();
    let input = CreateInput {
        issues: Some(group),
        cage: None,
        ..*input
    };
    let key = SLOT.key().unwrap();
    let receipt = creation::publish_unit(prepared(input))
        .map_err(|(e, _)| e)
        .unwrap();
    let submitted = owner
        .receipts()
        .initial_result(submit.receipt())
        .unwrap()
        .unwrap();
    let [submit_handle, other_handle] = *submitted.as_slice() else {
        panic!("the complete two-position result is required");
    };
    assert_ne!(submit_handle, other_handle);
    let stopped = stop_owner
        .receipts()
        .initial_result(stop.receipt())
        .unwrap()
        .unwrap();
    let [stop_handle] = *stopped.as_slice() else {
        panic!("the independent one-position result is required");
    };
    key.acknowledge().unwrap();
    assert_eq!(
        owner.receipts().initial_result(submit.receipt()),
        Ok(Some(submitted))
    );
    assert_eq!(
        stop_owner.receipts().initial_result(stop.receipt()),
        Ok(Some(stopped))
    );
    // Retain the complete group after one local installation is gone.
    // Reserving the first vacant position advances that same local generation.
    limen_server::cross::holding::CageSource::from_owner(owner)
        .release(other_handle, Slow)
        .unwrap();
    let later = owner.reserve().unwrap();
    assert_eq!(
        owner.receipts().initial_result(submit.receipt()),
        Ok(Some(submitted))
    );
    assert_eq!(
        owner.expose_handle(other_handle),
        Err(cage::Error::StaleHandle)
    );
    owner.receipts().cancel(later).unwrap();
    owner.receipts().forget(later).unwrap();
    owner.receipts().forget(submit.receipt()).unwrap();
    stop_owner.receipts().forget(stop.receipt()).unwrap();
    write("PASS unit founding group published with independent STOP\n");
    IssuedGroup {
        key,
        receipt,
        submit: submit_handle,
        stop: stop_handle,
        revocation: published_offer,
    }
}

#[inline(never)]
fn exercise_group(
    units: &'static limen_server::cross::continuation::UnitPool,
    owner: &CageOwner,
    stop_owner: &CageOwner,
    group: IssuedGroup,
    failed_offer: UnitRevocationReceipt,
) {
    let IssuedGroup {
        key,
        receipt,
        submit: submit_handle,
        stop: stop_handle,
        revocation: published_offer,
    } = group;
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
    let source = limen_server::cross::holding::CageSource::from_owner(owner);
    let stop_source = limen_server::cross::holding::CageSource::from_owner(stop_owner);
    assert_eq!(
        admission::submit_with_permit(units, &execution().room, (source, submit_handle), Slow),
        Err(AdmissionError::Source(
            limen_server::cross::holding::SourceError::Pend(
                limen_server::basis::pend::Error::Revoked
            )
        ))
    );
    assert!(SLOT.take_unit_object(key).unwrap().is_none());
    assert!(
        SLOT.take_supervised_unit_object(key, owner)
            .unwrap()
            .is_none()
    );
    close(owner);
    assert_eq!(
        execution_stop::stop_with_permit(
            units,
            &execution().room,
            (stop_source, stop_handle),
            Slow
        ),
        Ok(limen_server::cross::occupancy::stop::Stop::Selected)
    );
    ending::finish_end(units, &execution().room, receipt.unit).unwrap();
    assert_eq!(
        units.reap(receipt.unit),
        Err(limen_server::basis::unit::Error::Custody)
    );
    let object = SLOT
        .take_supervised_unit_object(key, stop_owner)
        .unwrap()
        .unwrap();
    assert!(
        SLOT.take_supervised_unit_object(key, stop_owner)
            .unwrap()
            .is_none()
    );
    object.revoke(Slow).unwrap();
    close(stop_owner);
    let returned = OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.unit(), receipt.unit);
    assert_eq!(custody.reap(units), Ok(End::Cancelled));
    super::unit_founding::reclaim_roots(&returned, 3);
    returned.retire(Slow).unwrap();
    write("PASS unit founding grants revoked and returned\n");
}

#[inline(never)]
fn reject_short_supply(
    token: PreparedUnit,
    owner: &CageOwner,
    submit: UnitReceivers,
    stop_owner: &CageOwner,
    stop: UnitReceivers,
) -> PreparedUnit {
    use limen_server::{
        basis::{
            pend::{self, Pend},
            unit::UnitPermit,
        },
        utils::allocator::treaty::pool::{self, Stable},
    };

    let pool = super::unit_material::records();
    let free = pool.capacity().unwrap().free;
    assert!(free >= 3);
    let mut occupied = [const { None }; 4096 / core::mem::size_of::<Stable<Pend<UnitPermit>>>()];
    for slot in &mut occupied[..free - 2] {
        pool.reserve(slot).unwrap();
    }
    let Err((FoundingError::Issue(IssueError::Pend(pend::Error::Pool(pool::Error::Full))), token)) =
        creation::publish_unit(token)
    else {
        panic!("the complete grant group must preflight shared capacity");
    };
    assert_eq!(pool.capacity().unwrap().free, 2);
    assert_eq!(owner.receipts().initial_result(submit.receipt()), Ok(None));
    assert_eq!(
        stop_owner.receipts().initial_result(stop.receipt()),
        Ok(None)
    );
    for reservation in occupied.into_iter().flatten() {
        reservation.cancel().ok().unwrap();
    }
    assert_eq!(pool.capacity().unwrap().free, free);
    token
}

fn prepare_and_return(current: &mut limen_server::cross::continuation::Current) -> u64 {
    super::trace_stack("ended creator entered");
    let key = SLOT.key().unwrap();
    let input = direct(ProcessorId::new(current.processor()));
    let permits = creation::CreatePermits {
        supervisor: None,
        cage: None,
        deck: None,
    };
    assert!(matches!(
        unsafe { current.prepare_delegated_child(key, input, permits) },
        Ok(Creation::Prepared(_))
    ));
    super::trace_stack("ended creator prepared child");
    38
}

fn ended_creator() {
    let resident = execution();
    let units = &resident.units;
    let creator =
        unsafe { limen_server::cross::founding::create(units, prepare_and_return) }.unwrap();
    write("TRACE ended creator created\n");
    admission::submit(units, &resident.room, creator).unwrap();
    write("TRACE ended creator submitted\n");
    let occupancy = dispatch(creator);
    super::trace_stack("ended creator left occupancy");
    let key = SLOT.key().unwrap();
    let token = key.take_over().unwrap();
    // The returning creator has already crossed BeginEnd. No owner can
    // publish this preparation even on a different processor or continuation.
    let Err((FoundingError::UnitNotLive, token)) = creation::publish_unit(token) else {
        panic!("creator exited with a private preparation");
    };
    assert_eq!(units.member(creator), Ok(None));
    finish(creator, occupancy, 38);
    assert_eq!(units.reap(creator), Ok(End::Returned { value: 38 }));
    assert!(matches!(
        creation::publish_unit(token),
        Err((FoundingError::Gone, _))
    ));
    key.cancel_pending().unwrap();
    key.acknowledge().unwrap();
    close(&FRESH.create().unwrap());
    super::trace_stack("ended creator preparation retired");
}
