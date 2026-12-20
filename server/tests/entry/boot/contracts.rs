#![no_std]

#[path = "../../basis/relations.rs"]
pub mod relations;

use limen_server::{
    basis::pend::{self, EdgeMaterial, HoldingSlot, Pend, PendPool, RootSupply, initial::Revoker},
    utils::{
        allocator::treaty::{
            self as allocator, AllocationConstruction,
            pool::{Pool, Stable},
        },
        sync::treaty::TurnMode,
    },
};

pub fn cancel(receiver: &'static AllocationConstruction) -> Result<(), allocator::Error> {
    receiver.shut()?;
    receiver.cancel(TurnMode::Fast)
}

pub fn revoke(revoker: &Revoker) -> Result<bool, pend::Error> {
    revoker.revoke()?;
    revoker.revoked()
}

#[cfg(contract = "receiver")]
pub fn raw_receiver(receiver: &'static AllocationConstruction) {
    let _ = &receiver.state;
}

#[cfg(contract = "role")]
pub fn raw_position(revoker: &Revoker) {
    let _ = &revoker.position;
}

#[cfg(contract = "mapping")]
pub fn raw_mapping(mapping: &metal::memory::access::treaty::ram::MappedRange<'_>) {
    let _ = &mapping.bytes;
}

#[cfg(contract = "material")]
pub fn raw_material(material: &limen_server::utils::allocator::treaty::MappedStorage<'_>) {
    let _ = &material.allocation;
}

#[cfg(contract = "mapping-move")]
pub fn reuse_mapping(mapping: metal::memory::access::treaty::ram::MappedRange<'_>) {
    let physical = mapping.physical();
    let offset = physical.length();
    let _ = mapping.split(offset);
    let _ = mapping.physical();
}

#[cfg(contract = "material-move")]
pub fn reuse_material(material: limen_server::utils::allocator::treaty::MappedStorage<'_>) {
    let _ = material.into_parts();
    let _ = material.id();
}

#[cfg(contract = "grant")]
pub fn raw_grant(source: &'static allocator::Allocator, description: allocator::RegionDescription) {
    let _ = unsafe { allocator::Grant::from_retired(source, description) };
}

#[cfg(contract = "return-authority")]
pub fn acknowledge_discovered_return(source: &allocator::Allocator, id: allocator::ReturnId) {
    let _ = source.acknowledge(id);
}

#[cfg(contract = "return-clone")]
pub fn duplicate_receipt(receipt: &allocator::ReturnReceipt) {
    let _ = Clone::clone(receipt);
}

#[cfg(contract = "return-construction")]
pub fn manufacture_receipt(source: &'static allocator::Allocator, id: allocator::ReturnId) {
    let _ = allocator::ReturnReceipt { source, id };
}

pub fn pooled_record(
    pool: &'static PendPool<u8>,
    receiver: &'static HoldingSlot<u8>,
) -> RootSupply<u8> {
    RootSupply::new(pool, receiver)
}

pub fn pooled_supply(
    pool: &'static Pool<'static, Stable<Pend<u8>>>,
    edges: &'static Pool<'static, EdgeMaterial>,
) -> PendPool<u8> {
    PendPool::new(pool, edges)
}

#[cfg(contract = "pend-scope-lifetime")]
pub fn short_scope(pool: &PendPool<u8>, receiver: &'static HoldingSlot<u8>) -> RootSupply<u8> {
    RootSupply::new(pool, receiver)
}

#[cfg(contract = "pend-pool-lifetime")]
pub fn short_pool(
    pool: &Pool<'static, Stable<Pend<u8>>>,
    edges: &'static Pool<'static, EdgeMaterial>,
) -> PendPool<u8> {
    PendPool::new(pool, edges)
}

#[cfg(contract = "pend-edge-lifetime")]
pub fn short_edges(
    pool: &'static Pool<'static, Stable<Pend<u8>>>,
    edges: &Pool<'static, EdgeMaterial>,
) -> PendPool<u8> {
    PendPool::new(pool, edges)
}

#[cfg(contract = "pend-pool-permit")]
pub fn wrong_pool_type(
    pool: &'static PendPool<u8>,
    receiver: &'static HoldingSlot<u16>,
) -> RootSupply<u16> {
    RootSupply::new(pool, receiver)
}

#[cfg(contract = "pend-pool-thread")]
pub fn non_send_sync_permit(
    pool: &'static Pool<'static, Stable<Pend<*const u8>>>,
    edges: &'static Pool<'static, EdgeMaterial>,
) -> PendPool<*const u8> {
    PendPool::new(pool, edges)
}

#[cfg(contract = "cage-close-owner")]
pub fn reserve_on_recovery(close: &limen_server::basis::cage::CageClose) {
    let _ = close.reserve();
}

#[cfg(contract = "cage-close-receipt")]
pub fn observe_on_recovery(
    close: &limen_server::basis::cage::CageClose,
    receive: limen_server::basis::cage::LocalReceive,
) {
    let _ = close.result(receive);
}

#[cfg(contract = "current-construction")]
pub fn reconstruct_current(
    original: limen_server::cross::continuation::Current,
) -> limen_server::cross::continuation::Current {
    limen_server::cross::continuation::Current { ..original }
}

#[cfg(contract = "room-construction")]
pub fn reconstruct_room(
    original: limen_server::basis::room::Room,
) -> limen_server::basis::room::Room {
    limen_server::basis::room::Room { ..original }
}

#[cfg(contract = "dispatcher-construction")]
pub fn reconstruct_dispatchers(
    original: metal::processor::treaty::DispatchSet<limen_server::basis::room::Occupancy>,
) -> metal::processor::treaty::DispatchSet<limen_server::basis::room::Occupancy> {
    metal::processor::treaty::DispatchSet { ..original }
}

#[cfg(contract = "local-qualification")]
pub fn forge_local_qualification(
    original: metal::processor::treaty::LocalExecution<'_, limen_server::basis::room::Occupancy>,
) {
    // Server may name a qualification, but only its executor can construct one.
    let _ = metal::processor::treaty::LocalExecution { ..original };
}

#[cfg(contract = "table-material-publication")]
pub fn publish_unaccepted(
    table: &metal::memory::mmu::internal::OwnedTable<
        limen_server::basis::material::table::CellPage,
    >,
    held: &mut limen_server::utils::sync::treaty::TurnAccess<'_>,
    id: metal::memory::mmu::table::TableId,
    material: limen_server::basis::material::table::PreparedPage,
) {
    // The material provider constructs the authorization under the joint Turn.
    let forged = limen_server::basis::material::table::PreparedPage { ..material };
    table.publish_preparation(held, id, forged);
}

#[cfg(contract = "table-preparation-move")]
pub fn reuse_preparation(
    table: &metal::memory::mmu::internal::OwnedTable<
        limen_server::basis::material::table::CellPage,
    >,
    held: &mut limen_server::utils::sync::treaty::TurnAccess<'_>,
    id: metal::memory::mmu::table::TableId,
    material: limen_server::basis::material::table::PreparedPage,
) {
    table.publish_preparation(held, id, material);
    table.publish_preparation(held, id, material);
}

#[cfg(contract = "table-private-material")]
pub fn access_unchecked(
    table: &metal::memory::mmu::internal::OwnedTable<
        limen_server::basis::material::table::CellPage,
    >,
    held: &mut limen_server::utils::sync::treaty::TurnAccess<'_>,
    id: metal::memory::mmu::table::TableId,
    slot: &'static limen_server::basis::material::CellStorage,
) {
    let _ = table.private_material_in(id, slot, held);
}

#[cfg(contract = "table-native-descriptor")]
pub fn raw_descriptor(_: metal::memory::mmu::internal::descriptor::LiveEntry) {}

#[cfg(contract = "table-format-alias")]
pub use metal::memory::mmu::treaty::InternalFormat;

#[cfg(contract = "table-native-switch")]
pub fn attach_native_switch(
    error: metal::memory::mmu::treaty::SwitchError,
) -> metal::memory::mmu::table::TableError<()> {
    metal::memory::mmu::table::TableError::Switch(error)
}

#[cfg(contract = "cell-root-alias")]
pub use limen_server::basis::material::table::Usage;

#[cfg(contract = "flat-holding-plan")]
pub fn expose_slot_plan(_: limen_server::basis::hold::slot::reference::SlotPlan) {}

#[cfg(contract = "history-cursor-construction")]
pub fn forge_history_cursor(
    original: limen_server::basis::hold::ContentHistoryCursor,
) -> limen_server::basis::hold::ContentHistoryCursor {
    limen_server::basis::hold::ContentHistoryCursor {
        next: 0,
        ..original
    }
}
