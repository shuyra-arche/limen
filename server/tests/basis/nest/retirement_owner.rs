//! Recover the original Nest close position from the publishing Cage.
use limen_server::{
    basis::{
        cage::{self, ObjectProgress, Published, ReturnedObject},
        nest::{NestClose, NestOwner},
        pend::{PendId, PooledRecord, RecordCursor, RecordDiscovery},
    },
    utils::sync::treaty::TurnMode::Fast,
};

pub(super) fn detach(
    object: &Published<NestOwner>,
    receiver: &'static NestClose,
) -> (NestOwner, ReturnedObject<NestOwner>) {
    object.revoke(Fast).unwrap();
    for _ in 0..16 {
        if object.advance(Fast).unwrap() == ObjectProgress::Detached {
            let returned = receiver.returned().unwrap().unwrap();
            return (returned.take().unwrap(), returned);
        }
    }
    panic!("management origin still retains a use");
}

/// Recover one exact authorization after the original logical owner has gone.
pub(super) fn root<P: Copy + Send + Sync>(
    original: PendId,
    mut discover: impl FnMut(&mut RecordCursor) -> Result<RecordDiscovery<P>, cage::Error>,
) -> PooledRecord<P> {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match discover(&mut cursor).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("the exact authorization root remains in its original pool")
}
