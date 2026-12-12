//! Return the complete set of original founding grants.

use limen_server::{
    basis::{
        cage::ReturnedObject,
        pend::{RecordCursor, RecordDiscovery},
        unit::UnitCustody,
    },
    utils::sync::treaty::TurnMode::Slow,
};

#[inline(never)]
pub(super) fn reclaim_roots(returned: &ReturnedObject<UnitCustody>, expected: usize) {
    let mut cursor = RecordCursor::default();
    let mut reclaimed = 0;
    for _ in 0..64 {
        match returned
            .discover_root(super::unit_material::supply(), &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(record) => {
                record.reclaim(Slow).unwrap();
                reclaimed += 1;
            }
            RecordDiscovery::More => {}
            RecordDiscovery::End => {
                assert_eq!(reclaimed, expected);
                return;
            }
        }
    }
    panic!("the original grant supply must settle its bounded pass")
}
