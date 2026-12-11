use limen_server::metal::module::treaty::Machine;
use limen_server::metal::{
    platform::description::treaty::devicetree::DeviceTree,
    platform::firmware::treaty::psci::{Conduit, PsciDescription},
    platform::firmware::uefi::DeviceTree as LoaderTree,
    processor::description::aarch64::cpu::Aarch64Cpus,
};
use metal_platform::uefi::PsciTransport;
use uefi::Status;

#[path = "../../../../../../verify/image/guest/uefi/pl011.rs"]
mod pl011;

pub const MACHINE: Machine = Machine::Aarch64;
pub const NAME: &str = "virt";

pub fn capture() -> Option<LoaderTree<'static>> {
    let validate = |bytes: &[u8]| {
        let tree = DeviceTree::new(bytes).map_err(|_| Status::COMPROMISED_DATA)?;
        let cpus = Aarch64Cpus::read(&tree)
            .map_err(|_| Status::COMPROMISED_DATA)?
            .ok_or(Status::NOT_FOUND)?;
        let mut candidates = cpus.candidates();
        let cpu = candidates.next().ok_or(Status::NOT_FOUND)?;
        if !cpu.enabled() || cpu.id() != processor() as u64 || candidates.next().is_some() {
            return Err(Status::COMPROMISED_DATA);
        }
        let psci = PsciDescription::read(&tree)
            .map_err(|_| Status::COMPROMISED_DATA)?
            .ok_or(Status::NOT_FOUND)?;
        if psci.conduit() != Conduit::Hvc {
            return Err(Status::UNSUPPORTED);
        }
        unsafe {
            let psci = psci
                .verify::<PsciTransport>()
                .map_err(|_| Status::UNSUPPORTED)?;
            psci.verify_affinity(usize::try_from(cpu.id()).unwrap(), true)
                .map_err(|_| Status::DEVICE_ERROR)?;
        }
        Ok(())
    };
    // The strict NX firmware retains the original config table through
    // capture and reserves the copied DTB throughout the loader handoff.
    let bytes = unsafe { metal_platform::uefi::copy_device_tree(validate) }.unwrap();
    Some(LoaderTree::Memory(bytes))
}

pub fn processor() -> usize {
    unsafe { metal_platform::uefi::boot_processor() }
}

pub fn write_byte(byte: u8) -> bool {
    // The owned QEMU virt profile supplies the identity-mapped PL011 window.
    unsafe { pl011::write_byte(0x0900_0000, byte) }
}

pub fn reset(_: bool) {
    // The profile runs firmware and the guest at EL1 with the HVC conduit.
    unsafe { Conduit::Hvc.system_off::<PsciTransport>() };
}

/// The caller has validated the entry and published its executable image.
pub unsafe fn query(entry: usize) -> u64 {
    let query = unsafe { core::mem::transmute::<usize, unsafe extern "C" fn() -> u64>(entry) };
    unsafe { query() }
}
