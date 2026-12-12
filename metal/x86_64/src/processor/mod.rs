pub mod descriptor;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod execution;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod local;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod startup;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub mod terminal;

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod protection;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub use protection::Native;

#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
pub(crate) fn flags() -> usize {
    let flags;
    unsafe { core::arch::asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags
}
