//! PSCI version and mandatory service negotiation on the chosen conduit.
use metal::firmware::psci::{PsciError, PsciVersion};
pub(crate) const SYSTEM_OFF: usize = 0x8400_0008;
pub(crate) const VERSION: usize = 0x8400_0000;
#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
pub(crate) const CPU_OFF: usize = 0x8400_0002;
pub(crate) const CPU_ON: usize = 0xc400_0003;
pub(crate) const AFFINITY_INFO: usize = 0xc400_0004;
pub(crate) const FEATURES: usize = 0x8400_000a;

pub(crate) fn verify(
    minimum: PsciVersion,
    mut call: impl FnMut(usize, usize) -> isize,
) -> Result<PsciVersion, PsciError> {
    let raw = call(VERSION, 0) as i32;
    if raw < 0 {
        return Err(PsciError::Firmware(raw));
    }
    let version = PsciVersion {
        major: (raw >> 16) as u16,
        minor: (raw & 0xffff) as u16,
    };

    if (version.major, version.minor) < (minimum.major, minimum.minor) {
        return Err(PsciError::Version);
    }
    if version.major >= 1 {
        for function in [CPU_ON, AFFINITY_INFO, SYSTEM_OFF] {
            let raw = call(FEATURES, function) as i32;
            if raw < 0 {
                return Err(PsciError::Firmware(raw));
            }
        }
    }
    Ok(version)
}
#[cfg(test)]
#[path = "../tests/firmware/psci.rs"]
mod tests;
