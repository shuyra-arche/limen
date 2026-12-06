//! Private Queue grant backing for standalone native wait scenarios.

use limen_server::entry::boot::Boot;
use limen_treaty::model::ByteLength;

#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../pend/material.rs"]
mod pend_material;
#[path = "queue_material.rs"]
mod queue_material;
#[cfg(target_os = "uefi")]
#[path = "../../entry/boot/material/window.rs"]
mod window;

pub(crate) use queue_material::{reclaim, supply};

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
    let (records, edges) = scope.split(split).unwrap();
    // The enclosing guest owns this checked private conventional extent.
    unsafe {
        let edges = pend_material::prepare(boot, edges);
        queue_material::prepare(boot, records, edges);
    }
}

pub(crate) fn finish() {
    queue_material::finish();
    pend_material::finish();
}
