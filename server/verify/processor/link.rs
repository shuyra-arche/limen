use std::env;

fn main() {
    assert_eq!(
        env::var("TARGET").as_deref(),
        Ok("riscv64gc-unknown-none-elf")
    );
    let script = env::var("DEP_METAL_PLATFORM_ELF_LINKER").expect("direct Platform ELF link input");
    let load = env::var("DEP_METAL_PLATFORM_IMAGE_LOAD").expect("Platform image load address");
    let dtb_end = env::var("DEP_METAL_PLATFORM_DTB_WINDOW_END").expect("Platform DTB window end");
    println!("cargo::rerun-if-changed={script}");
    println!("cargo::rustc-link-arg=-T{script}");
    println!("cargo::rustc-link-arg=--defsym=KERNEL_LOAD_ADDRESS={load}");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_START={load}");
    println!("cargo::rustc-link-arg=--defsym=DTB_WINDOW_END={dtb_end}");
}
