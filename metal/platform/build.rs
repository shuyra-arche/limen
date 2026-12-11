use std::{env, path::PathBuf};

#[path = "src/riscv64.rs"]
mod riscv64;

fn main() {
    if env::var("TARGET").as_deref() != Ok("riscv64gc-unknown-none-elf") {
        return;
    }
    let path = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let script = path.join("riscv64/linker.ld");
    println!("cargo::rerun-if-changed={}", script.display());
    println!("cargo::rerun-if-changed=src/riscv64.rs");
    println!("cargo::metadata=elf_linker={}", script.display());
    println!("cargo::metadata=image_load={:#x}", riscv64::IMAGE_LOAD);
    println!(
        "cargo::metadata=dtb_window_end={:#x}",
        riscv64::DTB_WINDOW_END
    );
}
