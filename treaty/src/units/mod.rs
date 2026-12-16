//! Service-local wire contracts. The authorized route selects the decoder.

pub mod communication;
pub mod execution;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegisterError {
    Invalid,
    Unsupported,
}
pub mod delivery;
