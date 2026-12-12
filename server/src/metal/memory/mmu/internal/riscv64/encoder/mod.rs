//! Contracts and admission for RV64 supervisor root encoders.

#[cfg(all(limen_target, target_arch = "riscv64"))]
mod binding;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub use binding::{Encoder, bind};

use {
    crate::metal::memory::mmu::{internal::riscv64::format::Format, treaty::GEOMETRY},
    metal::module::treaty::{Contract, Layout, Machine, ModuleUse, UseError},
};

/// Each offer identifies the exact SATP mode the independently linked
/// encoder can produce. All three use the same native v1 calling convention.
pub const fn contract(mode: Format) -> Contract<'static> {
    let name: &[u8] = match mode {
        Format::Sv39 => b"shuyra,sv39-root",
        Format::Sv48 => b"shuyra,sv48-root",
        Format::Sv57 => b"shuyra,sv57-root",
    };
    Contract::new(name, 2, 1)
}

/// Check exact offers and held dependencies while the caller still owns all
/// publication inputs.
pub fn check(
    mode: Format,
    layout: &Layout<'_>,
    dependencies: &[ModuleUse<'_>],
) -> Result<(), UseError> {
    if layout.machine() != Machine::Riscv64
        || layout
            .entry(contract(mode))
            .filter(|entry| entry.get() != 0)
            .is_none()
    {
        return Err(UseError::Interface);
    }
    geometry(dependencies)?;
    Ok(())
}

fn geometry<'borrow, 'provider>(
    dependencies: &'borrow [ModuleUse<'provider>],
) -> Result<&'borrow ModuleUse<'provider>, UseError> {
    let [geometry] = dependencies else {
        return Err(UseError::Interface);
    };
    (geometry.contract() == GEOMETRY
        && geometry.machine() == Machine::Riscv64
        && geometry.entry().get() != 0)
        .then_some(geometry)
        .ok_or(UseError::Interface)
}
