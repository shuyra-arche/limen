//! Actual Unit and Edge supply for standalone native Unit scenarios.

use limen_server::{self, entry::boot::Boot};
use limen_treaty::model::ByteLength;

#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../pend/material.rs"]
mod pend_material;
#[path = "roots.rs"]
pub(crate) mod roots;
#[path = "material.rs"]
mod unit_material;
#[cfg(target_os = "uefi")]
#[path = "../../entry/boot/material/window.rs"]
mod window;

pub(crate) use unit_material::supply;

#[cfg(target_os = "uefi")]
static WINDOW: window::Window<4> = window::Window::new();

#[cfg(target_os = "uefi")]
pub(crate) fn prepare_uefi() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

#[inline(never)]
pub(crate) fn prepare(boot: &Boot<'_>) {
    #[cfg(target_arch = "riscv64")]
    let scope = memory::extent(0x8440_0000, 0x8440_4000);
    #[cfg(target_os = "uefi")]
    let scope = WINDOW.inspect(boot);
    let split = scope.start().advance(ByteLength::new(2 * 4096)).unwrap();
    let (units, edges) = scope.split(split).unwrap();
    unsafe {
        let edges = pend_material::prepare(boot, edges);
        unit_material::prepare(boot, units, edges);
    }
}

pub(crate) fn finish() {
    unit_material::finish();
    pend_material::finish();
}
