use std::env;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(limen_target)");
    if matches!(
        env::var("TARGET").unwrap().as_str(),
        "riscv64gc-unknown-none-elf" | "aarch64-unknown-uefi" | "x86_64-unknown-uefi"
    ) {
        println!("cargo::rustc-cfg=limen_target");
    }
}
