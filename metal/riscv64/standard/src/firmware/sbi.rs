//! SBI BASE probing for the standard supervisor services.
use metal::firmware::{
    sbi::{Availability, Extensions},
    treaty::sbi::ProbeError,
};
pub(super) const DEBUG_CONSOLE: usize = 0x4442_434e;
pub(super) const SYSTEM_RESET: usize = 0x5352_5354;
pub(super) const HART_STATE_MANAGEMENT: usize = 0x0048_534d;
pub(super) const TIMER: usize = 0x5449_4d45;
pub(super) const INTER_PROCESSOR_INTERRUPT: usize = 0x0073_5049;

pub(super) fn extensions(mut base: impl FnMut(usize, usize) -> (isize, usize)) -> Extensions {
    // Terminal diagnostics may only select positively confirmed services.
    let modern = modern(&mut base).is_ok();
    Extensions {
        console: modern && supports(&mut base, DEBUG_CONSOLE) == Ok(true),
        reset: modern && supports(&mut base, SYSTEM_RESET) == Ok(true),
    }
}
pub(super) fn services(
    mut base: impl FnMut(usize, usize) -> (isize, usize),
) -> Result<Availability, ProbeError> {
    modern(&mut base)?;
    Ok(Availability {
        hart: supports(&mut base, HART_STATE_MANAGEMENT),
        timer: supports(&mut base, TIMER),
        ipi: supports(&mut base, INTER_PROCESSOR_INTERRUPT),
    })
}

fn modern(base: &mut impl FnMut(usize, usize) -> (isize, usize)) -> Result<(), ProbeError> {
    let (error, version) = base(0, 0);
    if error != 0 {
        return Err(ProbeError::Firmware(error));
    }
    if !(2..(1 << 31)).contains(&version) {
        return Err(ProbeError::Version(version));
    }
    Ok(())
}

fn supports(
    base: &mut impl FnMut(usize, usize) -> (isize, usize),
    extension: usize,
) -> Result<bool, ProbeError> {
    let (error, value) = base(3, extension);
    if error != 0 {
        return Err(ProbeError::Firmware(error));
    }
    Ok(value != 0)
}

#[cfg(test)]
#[path = "../../tests/firmware/sbi.rs"]
mod tests;
