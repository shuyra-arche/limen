mod profile;
use profile::Profile;

pub fn configure() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(limen_target)");
    println!("cargo::rustc-check-cfg=cfg(limen_handoff, values(\"sbi\", \"uefi\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_firmware, values(\"sbi\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_image, values(\"elf\", \"pecoff\"))");

    println!("cargo::rerun-if-changed={}", file!());
    let Some(profile) = Profile::current() else {
        return;
    };
    println!("cargo::rustc-cfg=limen_target");
    println!("cargo::rustc-cfg=limen_handoff=\"{}\"", profile.handoff());
    // Compile the native protocol. Services still require a BASE probe.
    if matches!(profile, Profile::Riscv64Sbi) {
        println!("cargo::rustc-cfg=limen_firmware=\"sbi\"");
    }
    println!("cargo::rustc-cfg=limen_image=\"{}\"", profile.image());
}
