//! Bounded recovery of the exact reservation record in its original Pool.
use limen_server::{
    basis::{
        mapping::NestReserve,
        pend::{PendId, PendPool, PooledRecord},
    },
    cross::custody::internal::Custody,
};

#[path = "../pend/find.rs"]
mod find;
pub(crate) use find::record;

pub(crate) fn root(
    owner: &Custody<'_, '_>,
    supply: &'static PendPool<NestReserve>,
    original: PendId,
) -> PooledRecord<NestReserve> {
    record(original, |cursor| {
        owner
            .nest()
            .locate(owner.id())
            .discover_reserve_root(supply, cursor, 64)
    })
}
