//! Exact child discovery through the actual Unit record supplier.

use limen_server::basis::{
    pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
    unit::UnitPermit,
};

pub(crate) fn discover(
    supply: &'static PendPool<UnitPermit>,
    original: PendId,
) -> PooledRecord<UnitPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the original derived Unit grant must remain discoverable");
}
