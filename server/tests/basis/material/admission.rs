use super::*;

#[test]
fn a_reopened_gate_cannot_be_released_by_its_previous_holder() {
    let mut gate = Admission::new(None);
    let first = gate.hold(7).unwrap();
    assert!(!gate.is_open() && !gate.is_shut());
    assert_eq!(gate.hold(8), Err(Error::Shut));
    assert_eq!(gate.shut(), Err(Error::Shut));
    gate.finish(first, Exit::Open).unwrap();
    assert!(gate.is_open());
    let second = gate.hold(7).unwrap();
    assert_ne!(first, second);
    assert_eq!(gate.finish(first, Exit::Open), Err(Error::Scope));
    assert_eq!(gate.current(), Some((second, &7)));
    gate.finish(second, Exit::Shut).unwrap();
    assert!(gate.is_shut());
    assert_eq!(gate.finish(second, Exit::Open), Err(Error::Scope));
    assert_eq!(gate.hold(9), Err(Error::Shut));
}

#[test]
fn initial_ownership_and_permanent_closure_have_different_exits() {
    let mut gate = Admission::new(Some(42));
    assert_eq!(gate.current(), Some((Generation::FIRST, &42)));
    gate.finish(Generation::FIRST, Exit::Open).unwrap();
    gate.shut().unwrap();
    assert!(gate.current().is_none() && gate.is_shut());
    assert_eq!(gate.original(Generation::FIRST), Err(Error::Scope));
}
