//! External Rust boundary of the opaque supplies and typed requests.
//! Compiled by the existing boot and resource compiler fixture.
#[cfg(contract = "basis-grip-identity")]
use limen_server::basis::cell;
#[cfg(contract = "basis-room-roles")]
use limen_server::basis::room;
use limen_server::basis::{cage, care, copy, hold, mapping, material, pager, sign, unit};
pub fn declaration(
    offer: hold::ContentEvidenceOffer,
) -> Result<(hold::FlatId, hold::data::Spec), limen_server::basis::pend::Error> {
    offer.terms(0)
}

#[cfg(contract = "basis-evidence-authority")]
pub fn sign_own_declaration(
    issuer: &hold::ContentEvidenceIssuer,
    original: hold::FlatId,
    spec: hold::data::Spec,
) {
    let _ = issuer.offer(original, [spec], ());
    let _ = hold::ContentEvidenceIssuer::begin_offer_locked::<hold::RecoverableObject>;
}

#[cfg(contract = "basis-evidence-terms")]
pub fn treat_declaration_as_evidence(spec: hold::data::Spec) {
    let _: hold::data::Evidence = spec;
    let _: hold::ContentEvidenceConsent = spec;
    let _: hold::ContentEvidenceOffer = spec;
}

pub static CONVERSION: hold::FlatConversion = hold::FlatConversion::new();
pub static CONTENT: hold::ContentConfirmation = hold::ContentConfirmation::new();

#[cfg(contract = "basis-receipt-kinds")]
pub fn exchange_receipts(
    conversion: hold::FlatConversion,
    wider: hold::FlatConversion<32>,
    content: hold::ContentConfirmation,
) {
    let _: hold::FlatConversion = content;
    let _: hold::ContentConfirmation = conversion;
    let _: hold::FlatConversion<32> = conversion;
    let _: hold::FlatConversion = wider;
}

#[cfg(contract = "basis-receipt-fields")]
pub fn open_receipts(conversion: hold::FlatConversion, content: hold::ContentConfirmation) {
    let _ = conversion.state;
    let _ = content.state;
}

#[cfg(contract = "basis-receipt-access")]
pub fn edit_receipts(conversion: hold::FlatConversion, content: hold::ContentConfirmation) {
    let _ = conversion.inspect(|_| ());
    let _ = content.inspect(|_| ());
    let _ = conversion.acknowledge_if(hold::Error::Scope, |_| true);
    let _ = content.acknowledge_if(hold::Error::Gone, |_| true);
}

pub static CARE: care::CareRequest = care::CareRequest::new();
pub static SLOT: hold::SlotRequest = hold::SlotRequest::new();

pub fn read(slot: hold::SlotRequestId, care: care::CareRequestId) {
    let _ = slot.receipt();
    let _ = care.observe();
    let _ = care.takeover_recorded();
}

pub fn manage_issuers(
    unit: &unit::PublishedUnit,
    queue: &copy::PublishedQueue<2>,
    fault: &pager::delivery::PublishedQueue,
    control: &material::direct::PublishedControl,
) {
    let _: &cage::Published<unit::UnitCustody> = unit.publication();
    let _: &cage::Published<copy::QueueOwner<2>> = queue.publication();
    let _: &cage::Published<pager::delivery::Owner> = fault.publication();
    let _: &cage::Published<material::direct::ControlOwner> = control.publication();
}

#[cfg(contract = "basis-management")]
pub fn manage_as_issuer(
    unit: cage::Published<unit::UnitCustody>,
    queue: cage::Published<copy::QueueOwner<2>>,
    fault: cage::Published<pager::delivery::Owner>,
    control: cage::Published<material::direct::ControlOwner>,
    flat: cage::Published<hold::FlatObject>,
) {
    let _: unit::PublishedUnit = unit;
    let _: copy::PublishedQueue<2> = queue;
    let _: pager::delivery::PublishedQueue = fault;
    let _: material::direct::PublishedControl = control;
    let _: hold::FlatIssuer = flat;
}

#[cfg(contract = "basis-unsealed")]
pub fn forge_issuer(
    unit: cage::Published<unit::UnitCustody>,
    queue: &copy::PublishedQueue<2>,
    flat: cage::Published<hold::FlatObject>,
    issuer: &hold::FlatIssuer,
) {
    let _ = unit.into_issuer((), ());
    let _ = flat.root_issuer((), ());
    let _ = queue.source(());
    let _ = issuer.origin(());
    let _ = issuer.original();
}

#[cfg(contract = "basis-issuer-move")]
pub fn duplicate_issuer(flat: hold::FlatIssuer, unit: unit::PublishedUnit) {
    let _ = (flat, flat);
    let _ = (unit, unit);
}

#[cfg(contract = "basis-position-roles")]
pub fn swap_positions(
    flat: hold::FlatId,
    decision: hold::data::DecisionId,
    slot: hold::SlotRequestId,
    nest: mapping::NestId,
    deck: mapping::DeckId,
) {
    let _: hold::data::DecisionId = flat;
    let _: hold::data::DecisionId = slot;
    let _: hold::FlatId = decision;
    let _: mapping::DeckId = nest;
    let _: mapping::NestId = deck;
}

#[cfg(contract = "basis-position-keys")]
pub fn detach_positions(decision: hold::data::DecisionId, nest: mapping::NestId) {
    let _ = decision.0;
    let _ = nest.0;
}

#[cfg(contract = "basis-position-issuers")]
pub fn split_positions(decision: hold::data::DecisionId, nest: mapping::NestId) {
    let _ = decision.key();
    let _ = decision.local();
    let _ = hold::data::DecisionId::issued;
    let _ = nest.storage();
    let _ = nest.generation();
}

#[cfg(contract = "basis-nest-authority")]
pub fn observe_as_management(
    id: mapping::NestId,
    deck: limen_server::basis::pend::HoldingAccess<mapping::DeckPermit>,
    management: limen_server::basis::pend::HoldingAccess<mapping::NestId>,
) {
    let _: limen_server::basis::pend::HoldingAccess<mapping::NestId> = id;
    let _: limen_server::basis::pend::HoldingAccess<mapping::NestId> = deck;
    let _: limen_server::basis::pend::HoldingAccess<mapping::DeckPermit> = management;
}

pub fn directory_entries(
    deck: mapping::DeckId,
    memo: mapping::MemoId,
    span: mapping::SpanId,
    request: pager::RecoveryRequestId,
    observation: mapping::ViewObservation,
) -> [mapping::NestId; 4] {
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
    deck: mapping::DeckId,
    memo: mapping::MemoId,
    span: mapping::SpanId,
    request: pager::RecoveryRequestId,
) {
    let _: mapping::DeckId = memo;
    let _: mapping::DeckId = span;
    let _: mapping::DeckId = request;
    let _: mapping::MemoId = deck;
    let _: mapping::MemoId = span;
    let _: mapping::MemoId = request;
    let _: mapping::SpanId = deck;
    let _: mapping::SpanId = memo;
    let _: mapping::SpanId = request;
    let _: pager::RecoveryRequestId = deck;
    let _: pager::RecoveryRequestId = memo;
    let _: pager::RecoveryRequestId = span;
}

#[cfg(contract = "basis-entry-keys")]
pub fn detach_keys(
    deck: mapping::DeckId,
    memo: mapping::MemoId,
    span: mapping::SpanId,
    request: pager::RecoveryRequestId,
) {
    let _ = deck.local();
    let _ = memo.local();
    let _ = span.local();
    let _ = request.local();
}

#[cfg(contract = "basis-view-observation")]
pub fn forge_observation(observation: mapping::ViewObservation) {
    let _ = observation.revision;
    let _ = observation.access;
    let _ = observation.stage;
}

pub fn discovery(
    history: hold::ContentHistoryDiscovery,
    access: material::grip::Step,
    record: limen_server::basis::pend::RecordDiscovery<hold::FlatPermit>,
) {
    if let hold::ContentHistoryDiscovery::Found(decision) = history {
        let _ = decision.id;
    }
    if let material::grip::Step::Found((consumer, id)) = access {
        let _: (material::grip::Consumer, material::grip::Id) = (consumer, id);
    }
    if let limen_server::basis::pend::RecordDiscovery::Found(issued) = record {
        let _ = issued.pend_id();
    }
}

pub fn observe_grip(
    palm: &material::grip::Palm,
) -> Result<Option<material::grip::Id>, material::Error> {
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
    history: hold::ContentHistoryDiscovery,
    access: material::grip::Step,
    record: limen_server::basis::pend::RecordDiscovery<hold::FlatPermit>,
) {
    let _: hold::ContentHistoryDiscovery = access;
    let _: material::grip::Step = history;
    let _: material::grip::Step = record;
}

#[cfg(contract = "basis-cursor")]
pub fn skip_history(mut cursor: hold::ContentHistoryCursor) {
    cursor.advance();
    let _ = cursor.position();
}

#[cfg(contract = "basis-ticket")]
pub fn interchange(slot: hold::SlotRequestId, care: care::CareRequestId) {
    let _: hold::SlotRequestId = care;
    let _: care::CareRequestId = slot;
}

#[cfg(contract = "basis-action")]
pub fn wrong_action(slot: hold::SlotRequestId, care: care::CareRequestId) {
    let _ = care.receipt();
    let _ = slot.takeover_recorded();
}

#[cfg(contract = "basis-care-cancel")]
pub fn cancel_without_controller(ticket: care::CareRequestId) {
    let _ = ticket.cancel();
}

#[cfg(contract = "basis-care-roles")]
pub fn maintain_without_acting_grant(
    ticket: care::CareRequestId,
    flat: &hold::Flat,
    at: hold::HeldAt,
    observer: limen_server::basis::pend::HoldingAccess<
        hold::FlatPermit,
        limen_server::basis::pend::Observe,
    >,
    physical: limen_server::basis::pend::HoldingAccess<material::CellPermit>,
    mode: limen_server::utils::sync::treaty::TurnMode,
) {
    let _ = ticket.accept(flat, at, observer, mode);
    let _ = ticket.begin(flat, at, physical, mode);
}

#[cfg(contract = "basis-map-commit")]
pub fn bypass_native_preparation_or_source_registration() {
    type Fixed = &'static limen_server::custody::fixed::Custody<'static, 'static>;
    let _ = mapping::CustodyPosition::map::<Fixed>;
    let _ = mapping::CustodyPosition::project::<Fixed>;
    let _ = hold::RecoveryWindow::attach;
    let _ = hold::RecoveryWindow::detach;
}

// Both Metal values are already returned by the idle tree. Naming those
// borrows grants neither access to the descriptor nor a safe publication.
type DevicePage<'a> =
    metal::memory::mmu::external::usage::PreparedPage<'a, material::table::CellPage>;
type DeviceEntry<'a, 'turn> =
    metal::memory::mmu::external::usage::CheckedPage<'a, 'turn, material::table::CellPage>;
use limen_server::utils::sync::treaty::TurnAccess;

pub fn check_device_page<'a, 'turn>(
    page: DevicePage<'a>,
    held: &mut TurnAccess<'turn>,
) -> Option<DeviceEntry<'a, 'turn>> {
    page.check(held).ok()
}

#[cfg(contract = "basis-native-boundary")]
pub fn impersonate_provider<T: mapping::Native<'static>>(
    _: mapping::MapPosition<'_>,
    _: mapping::view::ProjectPosition<'_>,
    _: mapping::Destination<'_>,
) {
}

#[cfg(contract = "basis-device-fields")]
pub fn select_device_entry(page: DevicePage<'_>, entry: DeviceEntry<'_, '_>) {
    let _ = page.receipt;
    let _ = entry.entry;
}

#[cfg(contract = "basis-device-move")]
pub fn replay_device_entry(page: DevicePage<'_>, entry: DeviceEntry<'_, '_>) {
    let _pages = (page, page);
    let _entries = (entry, entry);
}

#[cfg(contract = "basis-device-publish")]
pub fn publish_without_custody<'turn>(entry: DeviceEntry<'_, 'turn>, held: &mut TurnAccess<'turn>) {
    let _ = entry.publish(held);
}

#[cfg(contract = "basis-request")]
pub fn request_state(care: care::CareRequestId, slot: &hold::FlatStorage) {
    let _ = &SLOT.state;
    let _ = &CARE.state;
    let _ = &slot.state;
    let _ = care.0;
}

#[cfg(contract = "basis-issuer")]
pub fn original_issuer(slot: hold::SlotRequestId, care: care::CareRequestId) {
    let _ = hold::FlatId::at;
    let _ = hold::SlotRequestId::at;
    let _ = care::CareRequestId::at;
    let _ = slot.storage();
    let _ = care.generation();
}

pub const CELL: material::grip::Pool<1> = material::grip::Pool::new();
pub const DECISIONS: hold::ContentStorage<1> = hold::ContentStorage::new();
pub const SLOTS: hold::SlotStorage<1> = hold::SlotStorage::new();
pub const SPANS: mapping::SpanStorage<1> = mapping::SpanStorage::new();
pub const MEMOS: mapping::MemoStorage<1> = mapping::MemoStorage::new();
pub const VIEWS: mapping::ViewStorage<1> = mapping::ViewStorage::new();
pub const DECKS: mapping::DeckStorage<1> = mapping::DeckStorage::new();
pub const MEMBERS: mapping::MemberStorage<1> = mapping::MemberStorage::new();
pub const LINKS: mapping::LinkStorage<1> = mapping::LinkStorage::new();
pub const SOURCES: pager::RecoveryStorage<1> = pager::RecoveryStorage::new();
pub const REQUESTS: pager::RecoveryRequests<1> = pager::RecoveryRequests::new();
pub const WAITING: pager::RecoveryDecision = pager::RecoveryDecision::Waiting;
pub fn default_result() {
    let _decision = pager::RecoveryDecision::Cancelled;
}
pub const QUEUE: copy::QueueGrants<1> = copy::QueueGrants::new();
pub const TICK: sign::TickGrants<1> = sign::TickGrants::new();
pub const SUPERVISOR: unit::MemberStorage<1> = unit::MemberStorage::new();
pub const INSPECTIONS: unit::InspectionStorage<1> = unit::InspectionStorage::new();
pub const OBSERVERS: unit::ObserverStorage<1> = unit::ObserverStorage::new();
pub static ZERO: care::CareZero = care::CareZero::new();
pub static COPY: care::CareCopy = care::CareCopy::new();
pub fn claim(target: &'static hold::RecoveryReceiver) -> Result<hold::FlatRetirement, hold::Error> {
    let owner = hold::FlatRetirement::with_recovery(target)?;
    let _ = owner.delete_receiver();
    Ok(owner)
}
#[cfg(contract = "basis-wrong-storage")]
pub fn mixed_storage() {
    let _: mapping::SpanStorage<1> = MEMOS;
    let _: hold::SlotStorage<1> = SPANS;
    let _: mapping::MemberStorage<1> = DECKS;
    let _: material::grip::Pool<1> = DECISIONS;
    let _: mapping::ViewStorage<1> = MEMBERS;
    let _: pager::RecoveryStorage<1> = LINKS;
    let _: pager::RecoveryRequests<1> = SOURCES;
    let _: mapping::ViewStorage<1> = REQUESTS;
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
pub fn create_table(mut s: hold::ContentStorage<1>, mut v: mapping::ViewStorage<1>) {
    let _ = s.table(());
    let _ = v.table(());
}
#[cfg(contract = "basis-grant")]
pub fn use_delete_as_a_grant(receiver: &hold::RecoveryDeleteReceiver) {
    let _ = receiver.read();
    let _ = receiver.release();
    let _ = receiver.acknowledge();
}

pub fn take_returned(
    recovered: hold::RecoverableObject,
    ordinary: hold::FlatObject,
) -> [(hold::Flat, hold::FlatDelete); 2] {
    [recovered.into_parts(), ordinary.into_parts()]
}

#[cfg(contract = "basis-returned")]
pub fn exchange_roles(recovered: hold::RecoverableObject, ordinary: hold::FlatObject) {
    let _: hold::FlatObject = recovered;
    let _: hold::RecoverableObject = ordinary;
}

#[cfg(contract = "basis-republish")]
pub fn bypass_group() {
    let _ = hold::RecoverableObject::publish_in;
}

pub fn original_fault(
    notice: &pager::FaultNotice,
) -> (pager::RecoveryAttempt, pager::RecoveryAddress) {
    (notice.attempt(), notice.target())
}

#[cfg(contract = "basis-notice")]
pub fn change_nest(mut notice: pager::FaultNotice, replacement: pager::RecoveryAttempt) {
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
    nest: limen_server::basis::pend::HoldingAccess<mapping::NestId>,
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
    offer: hold::RecoveryOffer,
    consent: hold::RecoveryConsent,
    issuer: cage::consent::IssueId,
    receipt: cage::consent::ReceiveId,
) {
    let _: cage::consent::IssueId = receipt;
    let _: cage::consent::ReceiveId = issuer;
    let _: hold::RecoveryConsent = offer;
    let _: hold::RecoveryOffer = consent;
}

#[cfg(contract = "basis-fault-roles")]
pub fn exchange_fault_roles(
    push: pager::delivery::Push,
    pull: pager::delivery::Pull,
    owner: pager::delivery::Owner,
    close: pager::delivery::Close,
) {
    let _: pager::delivery::Pull = push;
    let _: pager::delivery::Push = pull;
    let _: pager::delivery::Owner = close;
    let _: pager::delivery::Close = owner;
}

#[cfg(contract = "basis-fault-move")]
pub fn duplicate_fault_custody(owner: pager::delivery::Owner, close: pager::delivery::Close) {
    let _pair = (owner, close);
    let _again = (owner, close);
}

#[cfg(contract = "basis-native-source")]
pub fn rebind_source(binding: limen_server::custody::internal::Binding) {
    let _ = binding.logical;
    let _ = binding.source;
}

#[cfg(contract = "basis-native-issuer")]
pub fn issue_source(binding: limen_server::custody::internal::Binding) {
    use limen_server::custody::internal::Binding;
    let _ = Binding::at;
    let _ = Binding::new;
    let _ = binding.position();
}

#[cfg(contract = "basis-native-position")]
pub fn exchange_source(
    binding: limen_server::custody::internal::Binding,
    position: limen_server::custody::internal::Binding<()>,
) {
    use limen_server::custody::internal::Binding;
    let _: Binding = position;
    let _: Binding<()> = binding;
}

#[cfg(contract = "basis-peer-fields")]
pub fn rewrite_peers(
    peers: &mut limen_server::custody::internal::SharedPeers<1>,
    observations: &mut limen_server::custody::internal::SharedAssociations,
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
    let _: limen_server::custody::internal::SharedPeers<1> = [a, b];
}
