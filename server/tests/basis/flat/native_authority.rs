//! Recover the exact ordinary Flat root independently of its receiving position.
use limen_server::basis::{
    cage::Published,
    flat::{FlatObject, FlatPermit},
    pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
};

pub(crate) fn root<D: Send + 'static>(
    supply: &'static PendPool<FlatPermit>,
    object: &Published<FlatObject<D>>,
    original: PendId,
) -> PooledRecord<FlatPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(supply, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Flat authority remains discoverable");
}
