//! The common verification image contract, independent of test ownership.

use std::{env, path::Path};

/// Select the guest entry and environment, then link the final image.
pub fn configure() {
    let selection = selection();
    selection.emit();
    let verify = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("verification workspace path");
    println!(
        "cargo::rerun-if-changed={}",
        verify.join("build/image.rs").display()
    );
    match selection.image {
        Image::Elf {
            script,
            load,
            dtb_window_end,
        } => elf(verify, &script, &load, &dtb_window_end),
        Image::PeCoff => println!("cargo::rustc-link-arg=/include:LIMEN_TEST_PLATFORM"),
    }
}

/// Select guest-support's entry and default environment without linking an image.
pub fn configure_guest() {
    selection().emit();
}

/// Admit the UEFI loader fixture only for a selected PE/COFF + UEFI image.
pub fn configure_uefi() {
    assert!(
        matches!(selection().image, Image::PeCoff),
        "UEFI fixture requires a PE/COFF + UEFI image"
    );
}

enum Image {
    Elf {
        script: String,
        load: String,
        dtb_window_end: String,
    },
    PeCoff,
}

struct Selection {
    image: Image,
    handoff: &'static str,
    environment: &'static str,
}

impl Selection {
    fn emit(&self) {
        println!("cargo::rustc-check-cfg=cfg(limen_handoff, values(\"sbi\", \"uefi\"))");
        println!(
            "cargo::rustc-check-cfg=cfg(limen_guest_environment, values(\"riscv64-sbi-virt\", \"aarch64-uefi-virt\", \"x86_64-uefi-q35\"))"
        );
        println!("cargo::rustc-cfg=limen_handoff=\"{}\"", self.handoff);
        println!(
            "cargo::rustc-cfg=limen_guest_environment=\"{}\"",
            self.environment
        );
    }
}

fn selection() -> Selection {
    println!(
        "cargo::rerun-if-changed={}/link.rs",
        env!("CARGO_MANIFEST_DIR")
    );
    let image = platform_input("DEP_METAL_PLATFORM_IMAGE_FORMAT");
    let handoff = platform_input("DEP_METAL_PLATFORM_HANDOFF");
    let (image, handoff) = match (image.as_str(), handoff.as_str()) {
        ("elf", "sbi") => (
            Image::Elf {
                script: platform_input("DEP_METAL_PLATFORM_ELF_LINKER"),
                load: platform_input("DEP_METAL_PLATFORM_IMAGE_LOAD"),
                dtb_window_end: platform_input("DEP_METAL_PLATFORM_DTB_WINDOW_END"),
            },
            "sbi",
        ),
        ("pecoff", "uefi") => {
            assert!(
                env::var_os("DEP_METAL_PLATFORM_ELF_LINKER").is_none(),
                "PE/COFF does not use the ELF linker script"
            );
            (Image::PeCoff, "uefi")
        }
        _ => panic!("unsupported verification image/handoff: {image}/{handoff}"),
    };
    let target = env::var("TARGET").expect("Cargo must select a verification target");
    // These are Verify's supported test environments, not Kernel capabilities.
    let environment = match (target.as_str(), &image, handoff) {
        ("riscv64gc-unknown-none-elf", Image::Elf { .. }, "sbi") => "riscv64-sbi-virt",
        ("aarch64-unknown-uefi", Image::PeCoff, "uefi") => "aarch64-uefi-virt",
        ("x86_64-unknown-uefi", Image::PeCoff, "uefi") => "x86_64-uefi-q35",
        _ => panic!("unsupported verification environment: {target}/{handoff}"),
    };
    Selection {
        image,
        handoff,
        environment,
    }
}

fn platform_input(name: &str) -> String {
    let input = env::var(name).unwrap_or_else(|_| panic!("Platform must export {name}"));
    assert!(!input.is_empty(), "Platform input {name} must not be empty");
    input
}

fn elf(verify: &Path, script: &str, load: &str, dtb_window_end: &str) {
    println!("cargo::rustc-link-arg=--undefined=LIMEN_TEST_PLATFORM");
    println!("cargo::rustc-link-arg=--defsym=KERNEL_LOAD_ADDRESS={load}");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_START={load}");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_END={dtb_window_end}");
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
