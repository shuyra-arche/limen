//! Actual shared Edge and independent record backing for native waits.

use limen_server::{self, entry::boot::Boot};
use limen_treaty::model::ByteLength;

#[path = "../copy/queue_material.rs"]
pub(crate) mod copy;
#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../pend/material.rs"]
mod pend_material;
#[path = "../pend/shut_material.rs"]
pub(crate) mod shut;
#[path = "../sign/material.rs"]
pub(crate) mod sign;
#[path = "../unit/material.rs"]
pub(crate) mod unit;
#[path = "../unit/roots.rs"]
pub(crate) mod unit_roots;
#[cfg(target_os = "uefi")]
#[path = "../../entry/boot/material/window.rs"]
mod window;

#[cfg(target_os = "uefi")]
static WINDOW: window::Window<10> = window::Window::new();

#[cfg(target_os = "uefi")]
pub(crate) fn prepare_uefi() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

#[inline(never)]
pub(crate) fn prepare(boot: &Boot<'_>) {
    #[cfg(target_arch = "riscv64")]
    let scope = memory::extent(0x8440_0000, 0x8440_a000);
    #[cfg(target_os = "uefi")]
    let scope = WINDOW.inspect(boot);
    let split = scope.start().advance(ByteLength::new(2 * 4096)).unwrap();
    let (queue, remaining) = scope.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * 4096))
        .unwrap();
    let (ticks, remaining) = remaining.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * 4096))
        .unwrap();
    let (units, remaining) = remaining.split(split).unwrap();
    let split = remaining
        .start()
        .advance(ByteLength::new(2 * 4096))
        .unwrap();
    let (observations, edges) = remaining.split(split).unwrap();
    // The enclosing guest owns this checked private conventional extent.
    unsafe {
        let edges = pend_material::prepare(boot, edges);
        copy::prepare(boot, queue, edges);
        sign::prepare(boot, ticks, edges);
        unit::prepare(boot, units, edges);
        shut::prepare(boot, observations, edges);
    }
}

pub(crate) fn finish() {
    copy::finish();
    sign::finish();
    unit::finish();
    shut::finish();
    pend_material::finish();
}
