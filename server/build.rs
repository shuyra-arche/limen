use std::{env, path::PathBuf};

const RISCV64_ELF_LINKER: &str = "src/metal/platform/image/elf/riscv64/linker.ld";

enum Handoff {
    Sbi,
    Uefi,
}

enum Image {
    Elf { linker: &'static str },
    PeCoff,
}

struct Profile {
    handoff: Handoff,
    image: Image,
    // Compile the native protocol; actual services still require a BASE probe.
    sbi: bool,
    cooperative: bool,
}

fn profile(target: &str, arch: &str, os: &str) -> Option<Profile> {
    match (target, arch, os) {
        ("riscv64gc-unknown-none-elf", "riscv64", "none") => Some(Profile {
            handoff: Handoff::Sbi,
            image: Image::Elf {
                linker: RISCV64_ELF_LINKER,
            },
            sbi: true,
            cooperative: true,
        }),
        ("x86_64-unknown-uefi", "x86_64", "uefi") | ("aarch64-unknown-uefi", "aarch64", "uefi") => {
            Some(Profile {
                handoff: Handoff::Uefi,
                image: Image::PeCoff,
                sbi: false,
                cooperative: true,
            })
        }
        _ => None,
    }
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(limen_target)");
    println!("cargo::rustc-check-cfg=cfg(limen_handoff, values(\"sbi\", \"uefi\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_firmware, values(\"sbi\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_image, values(\"elf\", \"pecoff\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_cooperative)");

    let target = env::var("TARGET").expect("Cargo target");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").expect("Cargo target architecture");
    let os = env::var("CARGO_CFG_TARGET_OS").expect("Cargo target OS");
    let Some(profile) = profile(&target, &arch, &os) else {
        return;
    };

    println!("cargo::rustc-cfg=limen_target");
    let handoff = match profile.handoff {
        Handoff::Sbi => "sbi",
        Handoff::Uefi => "uefi",
    };
    println!("cargo::rustc-cfg=limen_handoff=\"{handoff}\"");
    println!("cargo::metadata=handoff={handoff}");
    if profile.sbi {
        println!("cargo::rustc-cfg=limen_firmware=\"sbi\"");
    }
    if profile.cooperative {
        println!("cargo::rustc-cfg=limen_cooperative");
    }
    match profile.image {
        Image::Elf { linker } => {
            println!("cargo::rustc-cfg=limen_image=\"elf\"");
            println!("cargo::metadata=image_format=elf");
            let root =
                PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("kernel manifest path"));
            let script = root.join(linker);
            println!("cargo::rerun-if-changed={linker}");
            println!("cargo::metadata=linker_script={}", script.display());
        }
        Image::PeCoff => {
            println!("cargo::rustc-cfg=limen_image=\"pecoff\"");
            println!("cargo::metadata=image_format=pecoff");
        }
    }
}
