//! Hardware-selected binding control and its original typed effects.
use super::{Leaf, LeafAccess, edit::PreparedPage};
mod custody;
pub use custody::Custody;
pub mod peer;
mod provided;
pub use provided::RootSlot;
pub mod source;
mod typed;
pub use super::Error;
pub use provided::Receipt as RequesterBinding;
pub use source::ProvidedControl as Controller;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum UsePhase {
    Pending,
    Active,
    Withdrawn,
}
