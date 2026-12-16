//! Bounded recovery of the exact reservation record in its original Pool.
use limen_server::{
    basis::{
        nest::NestReserve,
        pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
    },
    cross::custody::internal::Custody,
};

pub(crate) fn root(
    owner: &Custody<'_, '_>,
    supply: &'static PendPool<NestReserve>,
    original: PendId,
) -> PooledRecord<NestReserve> {
    let mut cursor = RecordCursor::default();
    // The fixture supplies one actual record group. Each bounded step may
    // return one candidate before the end of that same group.
    for _ in 0..64 {
        match owner
            .nest()
            .locate(owner.id())
            .discover_reserve_root(supply, &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the exact reservation root remains in its original pool")
}

pub(crate) fn child(
    supply: &'static PendPool<NestReserve>,
    original: PendId,
) -> PooledRecord<NestReserve> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the exact reservation child remains in its original pool")
}
