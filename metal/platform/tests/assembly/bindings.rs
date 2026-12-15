//! Compile-only final-Image selections through Platform's public macro.
//! This consumer has no direct Metal, Backend or Server dependency.
#![no_std]

use metal_platform::qemu::machine;

#[cfg(any(probe = "default", probe = "duplicate"))]
machine::bind!();
#[cfg(probe = "duplicate")]
machine::bind!();

#[cfg(probe = "duplicate_modules")]
mod first {
    use super::machine;
    machine::bind!();
}
#[cfg(probe = "duplicate_modules")]
mod second {
    use super::machine;
    machine::bind!();
}

#[cfg(probe = "unknown")]
machine::bind!(unknown: ());

#[cfg(all(target_arch = "riscv64", probe = "translation"))]
machine::bind!(translation: machine::MmuRegisters);
#[cfg(all(target_arch = "riscv64", probe = "interrupt"))]
machine::bind!(interrupt: machine::SupervisorRegisters);
#[cfg(all(target_arch = "riscv64", probe = "both"))]
machine::bind!(
    translation: machine::MmuRegisters,
    interrupt: machine::SupervisorRegisters,
);
#[cfg(all(target_arch = "riscv64", probe = "reverse"))]
machine::bind!(
    interrupt: machine::SupervisorRegisters,
    translation: machine::MmuRegisters,
);
#[cfg(all(target_arch = "riscv64", probe = "duplicate_role"))]
machine::bind!(
    translation: machine::MmuRegisters,
    translation: machine::MmuRegisters,
);
#[cfg(all(target_arch = "riscv64", probe = "wrong_translation"))]
machine::bind!(translation: ());
#[cfg(all(target_arch = "riscv64", probe = "wrong_interrupt"))]
machine::bind!(interrupt: ());
