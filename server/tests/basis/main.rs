//! Public Basis contracts using the ordinary Host library.
use limen_server::{
    basis::unit::{Error, fault::FaultSlot},
    metal::sync::treaty::TurnAcquireError,
};

#[test]
fn fault_observation_requires_an_installed_processor() {
    let slot = FaultSlot::new();
    assert_eq!(
        slot.request(),
        Err(Error::Acquire(TurnAcquireError::Context))
    );
    assert_eq!(
        slot.restoring(),
        Err(Error::Acquire(TurnAcquireError::Context))
    );
}
