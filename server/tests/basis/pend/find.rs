//! Find one original root or child in the fixture's bounded record group.
use limen_server::basis::pend::{PendId, PooledRecord, RecordCursor, RecordDiscovery};

pub(crate) fn record<P: Copy + Send + Sync, E: core::fmt::Debug>(
    original: PendId,
    mut discover: impl FnMut(&mut RecordCursor) -> Result<RecordDiscovery<P>, E>,
) -> PooledRecord<P> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match discover(&mut cursor).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("expected the exact record in its original pool")
}
