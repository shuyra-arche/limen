//! Observe the actual retained mappings during execution of one accepted copy.

use super::{MaintenanceCopy, UseId};

pub(crate) fn while_copy_executing(
    copy: &'static MaintenanceCopy,
    ids: [UseId; 2],
    inspect: impl FnOnce(),
) {
    let claim = copy.0.claim(ids).unwrap().unwrap();
    inspect();
    // The fixture retains disjoint coherent RAM and excludes other users.
    unsafe { claim.copy() };
}
