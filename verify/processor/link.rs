use std::{env, path::PathBuf};

fn main() {
    let target = env::var("TARGET").expect("Cargo must select an independent Image target");
    match target.as_str() {
        "riscv64gc-unknown-none-elf" => elf(),
        "aarch64-unknown-uefi" | "x86_64-unknown-uefi" => {
            println!("cargo::rustc-link-arg=/include:LIMEN_TEST_PLATFORM");
        }
        _ => panic!("unsupported independent Processor Image target: {target}"),
    }
}

fn elf() {
    let script = env::var("DEP_METAL_PLATFORM_ELF_LINKER").expect("direct Platform ELF link input");
    let load = env::var("DEP_METAL_PLATFORM_IMAGE_LOAD").expect("Platform image load address");
    let dtb_end = env::var("DEP_METAL_PLATFORM_DTB_WINDOW_END").expect("Platform DTB window end");
    let declaration =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("Image manifest path"))
            .join("../linker.ld");
    println!("cargo::rerun-if-changed={script}");
    println!("cargo::rerun-if-changed={}", declaration.display());
    println!("cargo::rustc-link-arg=-T{script}");
    println!("cargo::rustc-link-arg=-T{}", declaration.display());
    println!("cargo::rustc-link-arg=--undefined=LIMEN_TEST_PLATFORM");
    println!("cargo::rustc-link-arg=--defsym=KERNEL_LOAD_ADDRESS={load}");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_START={load}");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_END={dtb_end}");
}
