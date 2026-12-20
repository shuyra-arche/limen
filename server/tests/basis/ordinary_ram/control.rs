//! Settle the original shared submission control independently of its worker.
use limen_server::{
    basis::{
        cage::{ObjectProgress, ObjectSlot},
        material::direct::{ControlOwner, Permit, PublishedControl},
        pend::{PendId, PendPool, RecordCursor, RecordDiscovery},
    },
    utils::sync::treaty::TurnMode::Fast,
};

pub(crate) fn finish(
    object: PublishedControl,
    slot: &'static ObjectSlot<ControlOwner>,
    supply: &'static PendPool<Permit>,
    originals: &[PendId],
) {
    let publication = object.publication();
    publication.revoke(Fast).unwrap();
    assert!((0..32).any(|_| publication.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = slot.returned().unwrap().unwrap();
    let owner = returned.take().unwrap();
    owner.shut().unwrap();
    for original in originals {
        let mut cursor = RecordCursor::default();
        let mut found = false;
        for _ in 0..64 {
            match returned.discover_root(supply, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) if record.pend_id() == *original => {
                    record.reclaim(Fast).unwrap();
                    found = true;
                    break;
                }
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        assert!(found, "exact direct control record remains discoverable");
    }
    returned.retire(Fast).unwrap();
}
