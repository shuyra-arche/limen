//! Checked device geometry never turns the address into ordinary RAM.
use metal::memory::access::treaty::register::{Error, RegisterWindow};
use metal::model::{ByteLength, InternalAddress, PhysicalAddress};

#[test]
fn device_window_rejects_invalid_geometry_before_access() {
    let physical = PhysicalAddress::new(0x1000)
        .range(ByteLength::new(16))
        .unwrap();
    assert_eq!(
        unsafe { RegisterWindow::admit(physical, InternalAddress::new(0)) }.err(),
        Some(Error::Range)
    );
    assert_eq!(
        unsafe { RegisterWindow::admit(physical, InternalAddress::new(usize::MAX as u64 - 7)) }
            .err(),
        Some(Error::Range)
    );
}

#[test]
fn a_restricted_window_cannot_reacquire_a_sibling_or_cross_its_end() {
    use metal::memory::register::RegisterRange;
    let parent = RegisterRange::new(0x1000, 64).unwrap();
    let child = parent.restrict(12, 16).unwrap();
    assert!(child.supports::<u32>(12));
    assert!(!child.supports::<u64>(0));
    assert!(child.supports::<u64>(4));
    assert!(!child.supports::<u64>(12));
    assert!(child.restrict(8, 9).is_err());
    assert!(child.restrict(usize::MAX, 2).is_err());
    assert!(!child.supports::<u32>(usize::MAX));
}
