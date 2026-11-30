//! Observe the actual retained mappings during execution of one accepted copy.

use super::{AccessId, MaintenanceCopy};

pub(crate) fn while_copy_executing(
    copy: &'static MaintenanceCopy,
    ids: [AccessId; 2],
    inspect: impl FnOnce(),
) {
    let [source, destination] = copy.0.claim(ids).unwrap().unwrap();
    inspect();
    // The fixture retains disjoint coherent RAM and excludes other users.
    unsafe { source.copy_to(destination) };
    copy.0.complete();
}
