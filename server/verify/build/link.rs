//! The common test-image linking contract, independent of test ownership.

use std::{env, path::Path};

pub fn configure() {
    let verify = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("verification workspace path");
    println!(
        "cargo::rerun-if-changed={}",
        verify.join("build/image.rs").display()
    );
    println!(
        "cargo::rerun-if-changed={}",
        verify.join("build/link.rs").display()
    );
    // The direct Kernel dependency publishes the selected native image contract.
    // Each final image package consumes that contract in its own build script.
    let image = env::var("DEP_SHUYRA_KERNEL_IMAGE_FORMAT")
        .expect("Kernel provider must export its image format");
    let handoff =
        env::var("DEP_SHUYRA_KERNEL_HANDOFF").expect("Kernel provider must export its handoff");
    match (image.as_str(), handoff.as_str()) {
        ("elf", "sbi") => elf(verify),
        ("pecoff", "uefi") => {
            assert!(
                env::var_os("DEP_SHUYRA_KERNEL_LINKER_SCRIPT").is_none(),
                "PE/COFF does not use the ELF linker script"
            );
            println!("cargo::rustc-link-arg=/include:LIMEN_TEST_PLATFORM");
        }
        _ => panic!("unsupported verification image/handoff: {image}/{handoff}"),
    }
}

fn elf(verify: &Path) {
    println!("cargo::rustc-link-arg=--undefined=LIMEN_TEST_PLATFORM");
    let script = env::var("DEP_SHUYRA_KERNEL_LINKER_SCRIPT")
        .expect("Kernel provider must export its linker script");
    println!("cargo::rustc-link-arg=--defsym=KERNEL_LOAD_ADDRESS=0x80200000");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_START=0x80200000");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_END=0x88000000");
    println!("cargo::rustc-link-arg=-T{script}");
    let extension = verify.join("image/elf/linker.ld");
    println!("cargo::rustc-link-arg=-T{}", extension.display());
    println!("cargo::rustc-link-arg=--entry=limen_test_image_entry");
    // Without a probe, the script aliases the wrapped reference directly
    // to the original function. Retain that definition through section GC.
    println!("cargo::rustc-link-arg=--wrap=limen_switch_context");
    println!("cargo::rustc-link-arg=--undefined=__real_limen_switch_context");
    println!("cargo::rerun-if-changed={script}");
    println!("cargo::rerun-if-changed={}", extension.display());
}
