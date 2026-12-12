mod profile;
use profile::Profile;

pub fn configure() {
    // Cargo tracks imported build-script modules through rustc dep-info.
    // file!() may be workspace-relative, while directives are package-relative.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(limen_target)");
    println!("cargo::rustc-check-cfg=cfg(limen_handoff, values(\"sbi\", \"uefi\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_firmware, values(\"sbi\"))");
    println!("cargo::rustc-check-cfg=cfg(limen_image, values(\"elf\", \"pecoff\"))");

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
