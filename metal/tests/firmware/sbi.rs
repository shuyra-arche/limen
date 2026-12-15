use super::{ProbeError, SbiServices};
use crate::firmware::sbi::Availability;

#[test]
fn extension_errors_absence_and_admission_remain_independent() {
    let error = ProbeError::Firmware(-2);
    let services = SbiServices::admit(Availability {
        hart: Ok(true),
        timer: Err(error),
        ipi: Ok(false),
    });
    assert!(services.hart_state_management().unwrap().is_some());
    assert_eq!(services.timer(), Err(error));
    assert_eq!(services.ipi(), Ok(None));

    let services = SbiServices::admit(Availability {
        hart: Err(error),
        timer: Ok(false),
        ipi: Ok(true),
    });
    assert_eq!(services.hart_state_management(), Err(error));
    assert_eq!(services.timer(), Ok(None));
    assert!(services.ipi().unwrap().is_some());
}
