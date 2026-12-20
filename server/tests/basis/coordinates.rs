//! Type-check one unmodified coordinate module per invocation. No peer,
//! owner, native custody, Turn or server library is available in this crate.
#![no_std]
#![allow(dead_code)]

// The common identity module re-exports types for other server owners.
#[cfg(any(coordinate = "cell", coordinate = "flat"))]
#[allow(unused_imports)]
#[path = "../../src/utils/identity/mod.rs"]
pub(crate) mod identity;

// Flat must compile without the interval index. Only the negative probe
// needs Lane to check that its backing table and tree stay private.
#[cfg(all(outside, coordinate = "flat"))]
#[path = "../../src/utils/index/mod.rs"]
pub(crate) mod index;
#[cfg(all(outside, coordinate = "flat"))]
#[path = "../../src/lane.rs"]
mod lane;

#[cfg(any(coordinate = "cell", coordinate = "flat"))]
mod utils {
    pub(crate) use crate::identity;
    #[cfg(all(outside, coordinate = "flat"))]
    pub(crate) use crate::index;
}

// Each issuer is otherwise empty. The negative cases are siblings of
// that issuer, as they would be inside Basis in the real library.
#[cfg(coordinate = "cell")]
mod material {
    #[path = "../../../src/basis/material/cell.rs"]
    pub mod cell;
}
#[cfg(coordinate = "flat")]
mod hold {
    #[path = "../../../src/basis/hold/flat.rs"]
    pub mod flat;
}
#[cfg(coordinate = "nest")]
mod mapping {
    #[path = "../../../src/basis/mapping/nest.rs"]
    pub mod nest;
}

#[cfg(all(outside, coordinate = "cell"))]
fn issue_cell() {
    let _ = material::cell::CellId::at::<()>;
}

#[cfg(all(outside, coordinate = "flat"))]
fn issue_holding() {
    let _ = hold::flat::HeldAt::<usize>::at;
    let _ = hold::flat::HeldAt::<usize>::local;
}

#[cfg(all(outside, coordinate = "flat"))]
fn bypass_lane<T: lane::Ranged + 'static>(lane: &lane::Lane<(), T>) {
    let _ = lane.records();
    let _ = &lane.records;
    let _ = &lane.tree;
}

#[cfg(all(outside, coordinate = "nest"))]
fn issue_address_layout() {
    let _ = mapping::nest::Layout::new;
}
