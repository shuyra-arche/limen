#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use limen_server::metal::interrupt::riscv64::internal::supervisor::Supervisor;

#[path = "../../../../server/tests/metal/interrupt/riscv64/external/native_plic.rs"]
mod plic;
#[path = "../../../../server/tests/metal/interrupt/riscv64/window.rs"]
mod reception;
#[path = "../../../../server/tests/metal/interrupt/riscv64/internal/timer/native_sstc.rs"]
mod sstc;

guest::entry! {
    platform: platform::Platform {
        sstc: platform::Setting::On,
        ..platform::Platform::native(2)
    },
    test: |boot| {
        assert!(boot.riscv_cpus().cpu(0).unwrap().enabled());
        assert!(boot.riscv_cpus().cpu(1).unwrap().enabled());
        assert!(boot.riscv_cpus().cpu(2).is_none());
        let mut reception = Supervisor::take().unwrap();
        plic::check(&boot, &mut reception);
        sstc::check(&boot, &mut reception.timer);
    },
}
