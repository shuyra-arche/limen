use std::{env, path::PathBuf};

#[path = "src/qemu/riscv64/placement.rs"]
mod riscv64;

#[path = "../image/profile.rs"]
mod profile;
use profile::Profile;

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let Some(profile) = Profile::current() else {
        return;
    };
    println!("cargo::metadata=image_format={}", profile.image());
    println!("cargo::metadata=handoff={}", profile.handoff());
    if matches!(profile, Profile::Riscv64Sbi) {
        rv64_elf();
    }
}

fn rv64_elf() {
    let path = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let script = path.join("riscv64/linker.ld");
    println!("cargo::rerun-if-changed={}", script.display());
    println!("cargo::rerun-if-changed=src/qemu/riscv64/placement.rs");
    println!("cargo::metadata=elf_linker={}", script.display());
    println!("cargo::metadata=image_load={:#x}", riscv64::IMAGE_LOAD);
    println!(
        "cargo::metadata=dtb_window_end={:#x}",
        riscv64::DTB_WINDOW_END
    );
}
