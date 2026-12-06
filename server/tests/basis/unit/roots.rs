//! Exact root discovery from the original Unit publication.

use super::limen_server::basis::{
    pend::{PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
    unit::{PublishedUnit, UnitPermit},
};

pub(crate) fn discover(
    object: &PublishedUnit,
    supply: &'static PendPool<UnitPermit>,
    original: PendId,
) -> PooledRecord<UnitPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object
            .publication()
            .discover_root(supply, &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the original Unit root must remain discoverable");
}
