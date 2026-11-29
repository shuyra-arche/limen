//! Native local address and stack controls.

use core::{arch::asm, cell::OnceCell, ptr};

use crate::metal::processor::{
    executor::local::Executor,
    treaty::local::{LocalAddress, LocalRegisters},
};

use super::minor::Launch;

/// Original resident storage addressed by the native local register.
pub(in crate::metal::processor::executor) struct Storage {
    pub(in crate::metal::processor::executor) executor: Executor,
    launch: OnceCell<Launch>,
}

// Only the entering processor initializes this record, before publishing GS.
// Later access is through its verified ordinary local storage. Other CPUs
// may retain the static material address but never read or write Launch.
unsafe impl Sync for Storage {}

impl Storage {
    pub(in crate::metal::processor::executor) const fn new() -> Self {
        Self {
            executor: Executor::new(),
            launch: OnceCell::new(),
        }
    }

    pub(super) fn launch(&self) -> Option<Launch> {
        self.launch.get().copied()
    }
}

const GS_BASE: u32 = 0xc000_0101;

pub(in crate::metal::processor::executor) struct Native;

// The local register names the exact supplied resident storage.
unsafe impl LocalAddress for Native {
    type Storage = Storage;

    fn address() -> usize {
        let (low, high): (u32, u32);
        unsafe {
            asm!("rdmsr", in("ecx") GS_BASE, out("eax") low, out("edx") high, options(nostack));
        }
        ((high as usize) << 32) | low as usize
    }
}

// Startup installs this same storage and observes the actual machine stack.
unsafe impl LocalRegisters for Native {
    unsafe fn install(storage: &'static Self::Storage) {
        // Capture the actual original startup relation before ordinary access.
        assert!(storage.launch.set(Launch::observe()).is_ok());
        unsafe { write_address(ptr::from_ref(storage).expose_provenance()) };
    }

    fn stack_pointer() -> usize {
        let sp: usize;
        unsafe { asm!("mov {}, rsp", out(reg) sp, options(nomem, nostack)) };
        sp
    }
}

unsafe fn write_address(address: usize) {
    unsafe {
        asm!("wrmsr", in("ecx") GS_BASE, in("eax") address as u32,
            in("edx") (address >> 32) as u32, options(nostack));
    }
}

/// Clear the inherited local register before installing the trusted entry.
pub(in crate::metal) unsafe fn clear_local() {
    unsafe { write_address(0) };
}
