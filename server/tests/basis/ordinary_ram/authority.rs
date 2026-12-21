//! Discover the original typed Cell authorization, independently of the receiver.
use limen_server::basis::{
    cage::Published,
    material::{CellObject, CellPermit},
    pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
};

/// Recover a root through its exact publishing origin.
pub(crate) fn root(
    supply: &'static PendPool<CellPermit>,
    object: &Published<CellObject>,
    original: PendId,
) -> PooledRecord<CellPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(supply, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Cell root must remain discoverable");
}
