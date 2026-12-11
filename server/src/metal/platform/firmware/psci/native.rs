//! Native PSCI calls through the verified conduit.
use super::Psci;

pub(in crate::metal::platform::firmware) const VERSION: usize = 0x8400_0000;
pub(in crate::metal::platform::firmware) const CPU_OFF: usize = 0x8400_0002;
pub(in crate::metal::platform::firmware) const CPU_ON: usize = 0xc400_0003;
pub(in crate::metal::platform::firmware) const AFFINITY_INFO: usize = 0xc400_0004;
pub(in crate::metal::platform::firmware) const FEATURES: usize = 0x8400_000a;

impl Psci {
    pub(in crate::metal) unsafe fn cpu_on(
        self,
        processor: usize,
        entry: *const (),
        context: usize,
    ) -> Result<(), isize> {
        match unsafe { self.call.invoke(CPU_ON, processor, entry.addr(), context) as i32 } {
            0 => Ok(()),
            code => Err(code as isize),
        }
    }
}
