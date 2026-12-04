#[path = "../../image/profile.rs"]
mod profile;

fn main() {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR").expect("package manifest path");
    profile::configure(&std::path::PathBuf::from(manifest).join("../.."));
}
