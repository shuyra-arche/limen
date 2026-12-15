pub mod context;
pub mod format;
#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub mod installation;

#[cfg(target_arch = "aarch64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
unsafe extern "Rust" {
    safe static LIMEN_ARM_TRANSLATION: crate::memory::mmu::arm::El1Operations;
}
