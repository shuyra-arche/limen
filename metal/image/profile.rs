//! Native target admission shared by every consumer of a Limen image.
use std::env;

#[derive(Clone, Copy)]
pub enum Profile {
    Riscv64Sbi,
    Uefi,
}

impl Profile {
    pub fn current() -> Option<Self> {
        println!("cargo::rerun-if-changed={}", file!());
        let target = env::var("TARGET").expect("Cargo target");
        let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo target architecture");
        let os = env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
        match (target.as_str(), arch.as_str(), os.as_str()) {
            ("riscv64gc-unknown-none-elf", "riscv64", "none") => Some(Self::Riscv64Sbi),
            ("x86_64-unknown-uefi", "x86_64", "uefi")
            | ("aarch64-unknown-uefi", "aarch64", "uefi") => Some(Self::Uefi),
            _ => None,
        }
    }

    pub fn handoff(self) -> &'static str {
        match self {
            Self::Riscv64Sbi => "sbi",
            Self::Uefi => "uefi",
        }
    }

    pub fn image(self) -> &'static str {
        match self {
            Self::Riscv64Sbi => "elf",
            Self::Uefi => "pecoff",
        }
    }
}
