//! Discover the exact derived Tick branch from its actual record supplier.

use super::limen_server::basis::{
    pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
    sign::SignPermit,
};

pub(super) fn discover(
    supply: &'static PendPool<SignPermit>,
    original: PendId,
) -> PooledRecord<SignPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("original Tick child must remain discoverable");
}
