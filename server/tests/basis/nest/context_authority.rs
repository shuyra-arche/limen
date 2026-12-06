//! Bounded retirement of released Context branches in their original supply.
use limen_server::{
    basis::{
        nest::{ContextPermit, Nest, NestId},
        pend::{self, PendId, PendPool, PooledRecord, RecordCursor, RecordDiscovery},
    },
    metal::sync::treaty::TurnMode::Fast,
};

pub(crate) fn child(
    supply: &'static PendPool<ContextPermit>,
    original: PendId,
) -> PooledRecord<ContextPermit> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the exact Context child remains in its original pool")
}

/// Settle each released leaf before its parent, then all available roots of
/// this exact Nest. Live holdings and registered uses retain their records.
pub(crate) fn settle(nest: &Nest, id: NestId, supply: &'static PendPool<ContextPermit>) {
    for _ in 0..5 {
        let mut cursor = RecordCursor::default();
        let mut changed = false;
        for _ in 0..64 {
            match supply.discover_child(&mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) => match record.reclaim(Fast) {
                    Ok(()) => changed = true,
                    Err(pend::Error::Installed | pend::Error::References) => {}
                    Err(error) => panic!("Context child retirement: {error:?}"),
                },
                RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        if !changed {
            break;
        }
    }
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match nest
            .discover_context_root(id, supply, &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(record) => match record.reclaim(Fast) {
                Ok(()) | Err(pend::Error::Installed | pend::Error::References) => {}
                Err(error) => panic!("Context root retirement: {error:?}"),
            },
            RecordDiscovery::More => {}
            RecordDiscovery::End => return,
        }
    }
    panic!("bounded Context record discovery did not finish")
}
