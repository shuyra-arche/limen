//! Compile-only compatibility between the original full Major macro and
//! the independent material and machine bindings. No firmware entry is run.
#![no_std]

use core::any::Any;
use metal::{boot::treaty::Admission, processor::treaty::LocalSupply};
use metal_platform::qemu::machine;

struct Supply(u8);

impl Supply {
    const fn new() -> Self {
        Self(0)
    }
}

// The compile-only Image retains this original resident material.
unsafe impl LocalSupply for Supply {
    unsafe fn bind(&'static self) -> &'static dyn Any {
        &self.0
    }
}

fn receive(_: Admission<'_>) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(probe = "legacy")]
machine::limen_riscv_execution!(machine::SupervisorExecution);
#[cfg(probe = "legacy")]
machine::limen_supervisor_interrupts!(machine::SupervisorRegisters);
#[cfg(probe = "legacy")]
machine::limen_instruction_publication!(machine::ImagePublication);
#[cfg(probe = "legacy")]
machine::limen_device_barrier!(machine::DeviceBarrier);
#[cfg(probe = "legacy")]
metal::limen_riscv_major!(
    stack: 64 * 1024,
    supply: Supply,
    protection: machine::ProcessorMasking,
    firmware: machine::SbiTransport,
    registers: machine::ProcessorRegisters,
    mmu: machine::MmuRegisters,
    startup: machine::SupervisorStartup,
    terminal: machine::SupervisorTerminal,
    receive: receive,
);

#[cfg(probe = "split")]
machine::bind!();
#[cfg(probe = "split")]
metal::boot::assembly::limen_riscv_material!(
    stack: 64 * 1024,
    supply: Supply,
    protection: machine::ProcessorMasking,
    firmware: machine::SbiTransport,
    receive: receive,
);
