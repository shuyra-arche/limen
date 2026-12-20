//! External Rust boundary of the opaque supplies and typed requests.
//! Compiled by the existing boot and resource compiler fixture.
#[cfg(contract = "basis-room-roles")]
use limen_server::basis::room;
use limen_server::basis::{cage, care, cell, copy, flat, material, nest, sign, unit};
pub fn declaration(
    offer: flat::ContentEvidenceOffer,
) -> Result<(flat::FlatId, flat::data::Spec), limen_server::basis::pend::Error> {
    offer.terms(0)
}

#[cfg(contract = "basis-evidence-authority")]
pub fn sign_own_declaration(
    issuer: &flat::ContentEvidenceIssuer,
    original: flat::FlatId,
    spec: flat::data::Spec,
) {
    let _ = issuer.offer(original, [spec], ());
    let _ = flat::ContentEvidenceIssuer::begin_offer_locked::<flat::RecoverableObject>;
}

#[cfg(contract = "basis-evidence-terms")]
pub fn treat_declaration_as_evidence(spec: flat::data::Spec) {
    let _: flat::data::Evidence = spec;
    let _: flat::ContentEvidenceConsent = spec;
    let _: flat::ContentEvidenceOffer = spec;
}

pub static CONVERSION: flat::FlatConversion = flat::FlatConversion::new();
pub static CONTENT: flat::ContentConfirmation = flat::ContentConfirmation::new();

#[cfg(contract = "basis-receipt-kinds")]
pub fn exchange_receipts(
    conversion: flat::FlatConversion,
    wider: flat::FlatConversion<32>,
    content: flat::ContentConfirmation,
) {
    let _: flat::FlatConversion = content;
    let _: flat::ContentConfirmation = conversion;
    let _: flat::FlatConversion<32> = conversion;
    let _: flat::FlatConversion = wider;
}

#[cfg(contract = "basis-receipt-fields")]
pub fn open_receipts(conversion: flat::FlatConversion, content: flat::ContentConfirmation) {
    let _ = conversion.state;
    let _ = content.state;
}

#[cfg(contract = "basis-receipt-access")]
pub fn edit_receipts(conversion: flat::FlatConversion, content: flat::ContentConfirmation) {
    let _ = conversion.inspect(|_| ());
    let _ = content.inspect(|_| ());
    let _ = conversion.acknowledge_if(flat::Error::Scope, |_| true);
    let _ = content.acknowledge_if(flat::Error::Gone, |_| true);
}

pub static CARE: care::CareRequest = care::CareRequest::new();
pub static SLOT: flat::SlotRequest = flat::SlotRequest::new();

pub fn read(slot: flat::SlotRequestId, care: care::CareRequestId) {
    let _ = slot.receipt();
    let _ = care.observe();
    let _ = care.takeover_recorded();
}

pub fn manage_issuers(
    unit: &unit::PublishedUnit,
    queue: &copy::PublishedQueue<2>,
    fault: &nest::delivery::PublishedQueue,
    control: &material::direct::PublishedControl,
) {
    let _: &cage::Published<unit::UnitCustody> = unit.publication();
    let _: &cage::Published<copy::QueueOwner<2>> = queue.publication();
    let _: &cage::Published<nest::delivery::Owner> = fault.publication();
    let _: &cage::Published<material::direct::ControlOwner> = control.publication();
}

#[cfg(contract = "basis-management")]
pub fn manage_as_issuer(
    unit: cage::Published<unit::UnitCustody>,
    queue: cage::Published<copy::QueueOwner<2>>,
    fault: cage::Published<nest::delivery::Owner>,
    control: cage::Published<material::direct::ControlOwner>,
    flat: cage::Published<flat::FlatObject>,
) {
    let _: unit::PublishedUnit = unit;
    let _: copy::PublishedQueue<2> = queue;
    let _: nest::delivery::PublishedQueue = fault;
    let _: material::direct::PublishedControl = control;
    let _: flat::FlatIssuer = flat;
}

#[cfg(contract = "basis-unsealed")]
pub fn forge_issuer(
    unit: cage::Published<unit::UnitCustody>,
    queue: &copy::PublishedQueue<2>,
    flat: cage::Published<flat::FlatObject>,
    issuer: &flat::FlatIssuer,
) {
    let _ = unit.into_issuer((), ());
    let _ = flat.root_issuer((), ());
    let _ = queue.source(());
    let _ = issuer.origin(());
    let _ = issuer.original();
}

#[cfg(contract = "basis-issuer-move")]
pub fn duplicate_issuer(flat: flat::FlatIssuer, unit: unit::PublishedUnit) {
    let _ = (flat, flat);
    let _ = (unit, unit);
}

#[cfg(contract = "basis-position-roles")]
pub fn swap_positions(
    flat: flat::FlatId,
    decision: flat::data::DecisionId,
    slot: flat::SlotRequestId,
    nest: nest::NestId,
    deck: nest::DeckId,
) {
    let _: flat::data::DecisionId = flat;
    let _: flat::data::DecisionId = slot;
    let _: flat::FlatId = decision;
    let _: nest::DeckId = nest;
    let _: nest::NestId = deck;
}

#[cfg(contract = "basis-position-keys")]
pub fn detach_positions(decision: flat::data::DecisionId, nest: nest::NestId) {
    let _ = decision.0;
    let _ = nest.0;
}

#[cfg(contract = "basis-position-issuers")]
pub fn split_positions(decision: flat::data::DecisionId, nest: nest::NestId) {
    let _ = decision.key();
    let _ = decision.local();
    let _ = flat::data::DecisionId::issued;
    let _ = nest.storage();
    let _ = nest.generation();
}

#[cfg(contract = "basis-nest-authority")]
pub fn observe_as_management(
    id: nest::NestId,
    deck: limen_server::basis::pend::HoldingAccess<nest::DeckPermit>,
    management: limen_server::basis::pend::HoldingAccess<nest::NestId>,
) {
    let _: limen_server::basis::pend::HoldingAccess<nest::NestId> = id;
    let _: limen_server::basis::pend::HoldingAccess<nest::NestId> = deck;
    let _: limen_server::basis::pend::HoldingAccess<nest::DeckPermit> = management;
}

pub fn directory_entries(
    deck: nest::DeckId,
    memo: nest::MemoId,
    span: nest::SpanId,
    request: nest::RecoveryRequestId,
    observation: nest::ViewObservation,
) -> [nest::NestId; 4] {
    let _ = (
        observation.phase(),
        observation.revision(),
        observation.access(),
    );
    let _ = (observation.target(), observation.target_access());
    [deck.nest(), memo.nest(), span.nest(), request.nest()]
}

#[cfg(contract = "basis-entries")]
pub fn exchange_entries(
    deck: nest::DeckId,
    memo: nest::MemoId,
    span: nest::SpanId,
    request: nest::RecoveryRequestId,
) {
    let _: nest::DeckId = memo;
    let _: nest::DeckId = span;
    let _: nest::DeckId = request;
    let _: nest::MemoId = deck;
    let _: nest::MemoId = span;
    let _: nest::MemoId = request;
    let _: nest::SpanId = deck;
    let _: nest::SpanId = memo;
    let _: nest::SpanId = request;
    let _: nest::RecoveryRequestId = deck;
    let _: nest::RecoveryRequestId = memo;
    let _: nest::RecoveryRequestId = span;
}

#[cfg(contract = "basis-entry-keys")]
pub fn detach_keys(
    deck: nest::DeckId,
    memo: nest::MemoId,
    span: nest::SpanId,
    request: nest::RecoveryRequestId,
) {
    let _ = deck.local();
    let _ = memo.local();
    let _ = span.local();
    let _ = request.local();
}

#[cfg(contract = "basis-view-observation")]
pub fn forge_observation(observation: nest::ViewObservation) {
    let _ = observation.revision;
    let _ = observation.access;
    let _ = observation.stage;
}

pub fn discovery(
    history: flat::ContentHistoryDiscovery,
    access: material::grip::Step,
    record: limen_server::basis::pend::RecordDiscovery<flat::FlatPermit>,
) {
    if let flat::ContentHistoryDiscovery::Found(decision) = history {
        let _ = decision.id;
    }
    if let material::grip::Step::Found((consumer, id)) = access {
        let _: (material::grip::Consumer, material::grip::Id) = (consumer, id);
    }
    if let limen_server::basis::pend::RecordDiscovery::Found(issued) = record {
        let _ = issued.pend_id();
    }
}

pub fn observe_grip(palm: &material::grip::Palm) -> Result<Option<material::grip::Id>, material::Error> {
    palm.observe()
}

#[cfg(contract = "basis-grip-fields")]
pub fn extract_grip(palm: &material::grip::Palm, id: material::grip::Id) {
    let _ = palm.0;
    let _ = id.0;
}

#[cfg(contract = "basis-grip-hint")]
pub fn discover_grip(palm: &'static material::grip::Palm, id: material::grip::Id) {
    let _ = palm.discover_access(id);
}

#[cfg(contract = "basis-grip-identity")]
pub fn exchange_grip(id: material::grip::Id, cell: cell::CellId) {
    let _: cell::CellId = id;
    let _: material::grip::Id = cell;
}

#[cfg(contract = "basis-discovery")]
pub fn exchange_discovery(
    history: flat::ContentHistoryDiscovery,
    access: material::grip::Step,
    record: limen_server::basis::pend::RecordDiscovery<flat::FlatPermit>,
) {
    let _: flat::ContentHistoryDiscovery = access;
    let _: material::grip::Step = history;
    let _: material::grip::Step = record;
}

#[cfg(contract = "basis-cursor")]
pub fn skip_history(mut cursor: flat::ContentHistoryCursor) {
    cursor.advance();
    let _ = cursor.position();
}

#[cfg(contract = "basis-ticket")]
pub fn interchange(slot: flat::SlotRequestId, care: care::CareRequestId) {
    let _: flat::SlotRequestId = care;
    let _: care::CareRequestId = slot;
}

#[cfg(contract = "basis-action")]
pub fn wrong_action(slot: flat::SlotRequestId, care: care::CareRequestId) {
    let _ = care.cancel();
    let _ = slot.takeover_recorded();
}

#[cfg(contract = "basis-request")]
pub fn request_state(care: care::CareRequestId, slot: &flat::FlatStorage) {
    let _ = &SLOT.state;
    let _ = &CARE.state;
    let _ = &slot.state;
    let _ = care.0;
}

#[cfg(contract = "basis-issuer")]
pub fn original_issuer(slot: flat::SlotRequestId, care: care::CareRequestId) {
    let _ = flat::FlatId::at;
    let _ = flat::SlotRequestId::at;
    let _ = care::CareRequestId::at;
    let _ = slot.storage();
    let _ = care.generation();
}

pub const CELL: material::grip::Pool<1> = material::grip::Pool::new();
pub const DECISIONS: flat::ContentStorage<1> = flat::ContentStorage::new();
pub const SLOTS: flat::SlotStorage<1> = flat::SlotStorage::new();
pub const SPANS: nest::SpanStorage<1> = nest::SpanStorage::new();
pub const MEMOS: nest::MemoStorage<1> = nest::MemoStorage::new();
pub const VIEWS: nest::ViewStorage<1> = nest::ViewStorage::new();
pub const DECKS: nest::DeckStorage<1> = nest::DeckStorage::new();
pub const MEMBERS: nest::MemberStorage<1> = nest::MemberStorage::new();
pub const LINKS: nest::LinkStorage<1> = nest::LinkStorage::new();
pub const SOURCES: nest::RecoveryStorage<1> = nest::RecoveryStorage::new();
pub const REQUESTS: nest::RecoveryRequests<1> = nest::RecoveryRequests::new();
pub const WAITING: nest::RecoveryDecision = nest::RecoveryDecision::Waiting;
pub fn default_result() {
    let _decision = nest::RecoveryDecision::Cancelled;
}
pub const QUEUE: copy::QueueGrants<1> = copy::QueueGrants::new();
pub const TICK: sign::TickGrants<1> = sign::TickGrants::new();
pub const SUPERVISOR: unit::MemberStorage<1> = unit::MemberStorage::new();
pub const INSPECTIONS: unit::InspectionStorage<1> = unit::InspectionStorage::new();
pub const OBSERVERS: unit::ObserverStorage<1> = unit::ObserverStorage::new();
pub static ZERO: care::CareZero = care::CareZero::new();
pub static COPY: care::CareCopy = care::CareCopy::new();
pub fn claim(target: &'static flat::RecoveryReceiver) -> Result<flat::FlatRetirement, flat::Error> {
    let owner = flat::FlatRetirement::with_recovery(target)?;
    let _ = owner.delete_receiver();
    Ok(owner)
}
#[cfg(contract = "basis-wrong-storage")]
pub fn mixed_storage() {
    let _: nest::SpanStorage<1> = MEMOS;
    let _: flat::SlotStorage<1> = SPANS;
    let _: nest::MemberStorage<1> = DECKS;
    let _: material::grip::Pool<1> = DECISIONS;
    let _: nest::ViewStorage<1> = MEMBERS;
    let _: nest::RecoveryStorage<1> = LINKS;
    let _: nest::RecoveryRequests<1> = SOURCES;
    let _: nest::ViewStorage<1> = REQUESTS;
    let _: unit::InspectionStorage<1> = OBSERVERS;
    let _: sign::TickGrants<1> = SUPERVISOR;
    let _: copy::QueueGrants<1> = INSPECTIONS;
    let _: &'static care::CareCopy = &ZERO;
    let _: &'static care::CareZero = &COPY;
}
#[cfg(contract = "basis-fields")]
pub fn read_private_positions() {
    let _ = SLOTS.entries;
    let _ = MEMOS.links;
    let _ = REQUESTS.0;
    let _ = CELL.0;
    let _ = VIEWS.0;
    let _ = &ZERO.effect;
    let _ = &COPY.position;
}
#[cfg(contract = "basis-table")]
pub fn create_table(mut s: flat::ContentStorage<1>, mut v: nest::ViewStorage<1>) {
    let _ = s.table(());
    let _ = v.table(());
}
#[cfg(contract = "basis-grant")]
pub fn use_delete_as_a_grant(receiver: &flat::RecoveryDeleteReceiver) {
    let _ = receiver.read();
    let _ = receiver.release();
    let _ = receiver.acknowledge();
}

pub fn take_returned(
    recovered: flat::RecoverableObject,
    ordinary: flat::FlatObject,
) -> [(flat::Flat, flat::FlatDelete); 2] {
    [recovered.into_parts(), ordinary.into_parts()]
}

#[cfg(contract = "basis-returned")]
pub fn exchange_roles(recovered: flat::RecoverableObject, ordinary: flat::FlatObject) {
    let _: flat::FlatObject = recovered;
    let _: flat::RecoverableObject = ordinary;
}

#[cfg(contract = "basis-republish")]
pub fn bypass_group() {
    let _ = flat::RecoverableObject::publish_in;
}

pub fn original_fault(
    notice: &nest::FaultNotice,
) -> (nest::RecoveryAttempt, nest::RecoveryAddress) {
    (notice.attempt(), notice.target())
}

#[cfg(contract = "basis-notice")]
pub fn change_nest(mut notice: nest::FaultNotice, replacement: nest::RecoveryAttempt) {
    notice.attempt = replacement;
    let _ = notice.span;
    let _ = notice.deck;
}

#[cfg(contract = "basis-cage-custody")]
pub fn exchange_custody(
    owner: cage::CageOwner,
    close: cage::CageClose,
    receipts: cage::CageReceipts,
) {
    let _: cage::CageReceipts = owner;
    let _: cage::CageClose = owner;
    let _: cage::CageOwner = close;
    let _: cage::CageReceipts = close;
    let _: cage::CageOwner = receipts;
    let _: cage::CageClose = receipts;
}

#[cfg(contract = "basis-cage-custody-move")]
pub fn duplicate_custody(
    owner: cage::CageOwner,
    close: cage::CageClose,
    receipts: cage::CageReceipts,
) {
    let _ = (owner, owner);
    let _ = (close, close);
    let _ = (receipts, receipts);
}

#[cfg(contract = "basis-cage-authority")]
pub fn identity_as_bind(
    id: cage::CageId,
    locator: cage::CageLocator,
    nest: limen_server::basis::pend::HoldingAccess<nest::NestId>,
) {
    let _: limen_server::basis::pend::HoldingAccess<cage::CageId> = id;
    let _: limen_server::basis::pend::HoldingAccess<cage::CageId> = locator;
    let _: limen_server::basis::pend::HoldingAccess<cage::CageId> = nest;
}

#[cfg(contract = "basis-cage-key")]
pub fn borrow_by_identity(id: cage::CageId) {
    let _ = id.locator();
}

#[cfg(contract = "basis-cage-roles")]
pub fn substitute(
    id: cage::CageId,
    copy: cage::CopyReceive,
    receive: cage::LocalReceive,
    handle: cage::LocalHandle,
) {
    let _: cage::LocalReceive = handle;
    let _: cage::LocalHandle = receive;
    let _: cage::CageLocator = id;
    let _: cage::CopyDelivery = copy;
}

pub fn appointed(owner: &cage::CageOwner, copy: cage::CopyReceive) {
    let _: cage::CageId = owner.reference().id();
    let _: Result<cage::CopyDelivery, _> = owner.copy_delivery(copy);
}

#[cfg(contract = "basis-room-roles")]
pub fn exchange_attachments(observed: room::Participation, funded: room::FundId) {
    let _: room::FundId = observed;
    let _: room::Participation = funded;
}

#[cfg(contract = "basis-copy-ids")]
pub fn exchange_queue_ids(reservation: copy::ReservationId, message: copy::MessageId) {
    let _: copy::MessageId = reservation;
    let _: copy::ReservationId = message;
}

#[cfg(contract = "basis-copy-fields")]
pub fn detach_queue_keys(
    reservation: copy::ReservationId,
    message: copy::MessageId,
    pull: copy::PullKey,
) {
    let _ = reservation.0;
    let _ = message.0;
    let _ = pull.0;
}

#[cfg(contract = "basis-copy-terms")]
pub fn substitute_terms(copy: cage::CopyReceive) {
    let _ = copy.receipt;
    let _ = copy.queue;
    let _ = copy.maximum;
    let _ = copy.kind;
}

#[cfg(contract = "basis-group-roles")]
pub fn exchange_group_roles(
    offer: flat::RecoveryOffer,
    consent: flat::RecoveryConsent,
    issuer: cage::consent::IssueId,
    receipt: cage::consent::ReceiveId,
) {
    let _: cage::consent::IssueId = receipt;
    let _: cage::consent::ReceiveId = issuer;
    let _: flat::RecoveryConsent = offer;
    let _: flat::RecoveryOffer = consent;
}

#[cfg(contract = "basis-fault-roles")]
pub fn exchange_fault_roles(
    push: nest::delivery::Push,
    pull: nest::delivery::Pull,
    owner: nest::delivery::Owner,
    close: nest::delivery::Close,
) {
    let _: nest::delivery::Pull = push;
    let _: nest::delivery::Push = pull;
    let _: nest::delivery::Owner = close;
    let _: nest::delivery::Close = owner;
}

#[cfg(contract = "basis-fault-move")]
pub fn duplicate_fault_custody(owner: nest::delivery::Owner, close: nest::delivery::Close) {
    let _pair = (owner, close);
    let _again = (owner, close);
}

#[cfg(contract = "basis-native-source")]
pub fn rebind_source(binding: limen_server::cross::custody::internal::Binding) {
    let _ = binding.logical;
    let _ = binding.source;
}

#[cfg(contract = "basis-native-issuer")]
pub fn issue_source(binding: limen_server::cross::custody::internal::Binding) {
    use limen_server::cross::custody::internal::Binding;
    let _ = Binding::at;
    let _ = Binding::new;
    let _ = binding.position();
}

#[cfg(contract = "basis-native-position")]
pub fn exchange_source(
    binding: limen_server::cross::custody::internal::Binding,
    position: limen_server::cross::custody::internal::Binding<()>,
) {
    use limen_server::cross::custody::internal::Binding;
    let _: Binding = position;
    let _: Binding<()> = binding;
}

#[cfg(contract = "basis-peer-fields")]
pub fn rewrite_peers(
    peers: &mut limen_server::cross::custody::internal::SharedPeers<1>,
    observations: &mut limen_server::cross::custody::internal::SharedAssociations,
) {
    peers[0].entries[0] = None;
    let entry = observations[0].as_mut().unwrap();
    let _ = entry.audience;
    let _ = entry.generation;
    entry.state = false;
}

#[cfg(contract = "basis-peer-reuse")]
pub fn reuse_paid_positions(slot: &'static mut metal::memory::mmu::internal::PeerSlots<1>) {
    let _ = slot.into_positions();
    let _ = slot.into_positions();
}

#[cfg(contract = "basis-peer-length")]
pub fn uneven_pair(
    a: metal::memory::mmu::internal::PeerSlots<1>,
    b: metal::memory::mmu::internal::PeerSlots<2>,
) {
    let _: limen_server::cross::custody::internal::SharedPeers<1> = [a, b];
}
