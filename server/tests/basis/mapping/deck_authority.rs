//! Bounded retirement of released Context branches in their original supply.
use limen_server::{
    basis::{
        mapping::{DeckPermit, NestId, NestStorage},
        pend::{self, PendPool, RecordCursor, RecordDiscovery},
    },
    utils::sync::treaty::TurnMode::Fast,
};

/// Settle each released leaf before its parent, then all available roots of
/// this exact Nest. Live holdings and registered uses retain their records.
pub(crate) fn settle(nest: &NestStorage, id: NestId, supply: &'static PendPool<DeckPermit>) {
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
            .locate(id)
            .discover_deck_root(supply, &mut cursor, 64)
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
