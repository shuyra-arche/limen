use std::{env, path::PathBuf};

#[path = "src/riscv64/mod.rs"]
mod riscv64;

fn main() {
    match env::var("TARGET").as_deref() {
        Ok("riscv64gc-unknown-none-elf") => {
            println!("cargo::metadata=image_format=elf");
            println!("cargo::metadata=handoff=sbi");
            rv64_elf();
        }
        Ok("aarch64-unknown-uefi" | "x86_64-unknown-uefi") => {
            println!("cargo::metadata=image_format=pecoff");
            println!("cargo::metadata=handoff=uefi");
        }
        _ => {}
    }
}

fn rv64_elf() {
    let path = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let script = path.join("riscv64/linker.ld");
    println!("cargo::rerun-if-changed={}", script.display());
    println!("cargo::rerun-if-changed=src/riscv64/mod.rs");
    println!("cargo::metadata=elf_linker={}", script.display());
    println!("cargo::metadata=image_load={:#x}", riscv64::IMAGE_LOAD);
    println!(
        "cargo::metadata=dtb_window_end={:#x}",
        riscv64::DTB_WINDOW_END
    );
}
