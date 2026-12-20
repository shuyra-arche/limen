//! Type-check one unmodified coordinate module per invocation. No peer,
//! owner, native custody, Turn or server library is available in this crate.
#![no_std]
#![allow(dead_code)]

// The common identity module re-exports types for other server owners.
#[cfg(any(coordinate = "cell", coordinate = "flat"))]
#[allow(unused_imports)]
#[path = "../../src/utils/identity/mod.rs"]
pub(crate) mod identity;
#[cfg(coordinate = "flat")]
#[path = "../../src/utils/index/mod.rs"]
pub(crate) mod index;

#[cfg(any(coordinate = "cell", coordinate = "flat"))]
mod utils {
    pub(crate) use crate::identity;
    #[cfg(coordinate = "flat")]
    pub(crate) use crate::index;
}

#[cfg(coordinate = "cell")]
#[path = "../../src/basis/cell.rs"]
mod cell;
#[cfg(coordinate = "flat")]
#[path = "../../src/basis/flat.rs"]
mod flat;
#[cfg(coordinate = "nest")]
#[path = "../../src/basis/nest.rs"]
mod nest;
