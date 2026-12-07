//! The Unit's original continuation and terminal settlement.
pub mod ending;

pub(in crate::cross) const fn settlement_nodes(has_nest: bool, has_cage: bool) -> usize {
    2 + has_nest as usize + has_cage as usize
}
