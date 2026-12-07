//! Native Copy cost measurement; the source is identical in both probe trees.
#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

#[path = "../../../benches/basis/copy/fifo.rs"]
mod fifo;
#[path = "../../../benches/metal/machine/local.rs"]
mod local;
#[path = "../../../benches/metal/machine/mod.rs"]
mod machine;
#[path = "../../../tests/entry/boot/material/memory.rs"]
mod memory;
#[path = "../../../tests/basis/pend/material.rs"]
mod pend_material;
#[path = "../../../tests/basis/copy/queue_material.rs"]
mod queue_material;
#[cfg(target_os = "uefi")]
#[path = "../../../tests/entry/boot/material/window.rs"]
mod window;

guest::entry! {
    platform: local::PLATFORM,
    prepare: fifo::prepare_uefi,
    major: (32 * 1024, 13),
    bench: |boot| {
        machine::observe::<{ local::PLATFORM.processors as usize }>(&boot, |clock, _| {
            fifo::measure(&boot, clock)
        })
    },
}
