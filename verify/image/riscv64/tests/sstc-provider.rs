#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::platform;
use metal::interrupt::treaty::reception::supervisor::Supervisor;

#[path = "../../../../server/tests/metal/interrupt/riscv64/external/native_plic.rs"]
mod plic;
#[path = "providers/sstc.rs"]
mod provider;
#[path = "../../../../server/tests/metal/interrupt/riscv64/window.rs"]
mod reception;
#[path = "../../../../server/tests/metal/interrupt/riscv64/internal/timer/native_sstc.rs"]
mod sstc;

guest::entry! {
    platform: platform::Platform::riscv64_virt(2, metal_platform::qemu::riscv64::virt_plic::INTERRUPTS),
    major: (192 * 1024, 32),
    test: |boot| {
        assert!(boot.riscv_cpus().cpu(0).unwrap().enabled());
        assert!(boot.riscv_cpus().cpu(1).unwrap().enabled());
        assert!(boot.riscv_cpus().cpu(2).is_none());
        let mut reception = Supervisor::take().unwrap();
        plic::check(&boot, &mut reception);
        provider::check_providers(&boot, &mut reception.timer);
        let second = provider::snapshot(1);
        // Keep the same timer/IRQ consumer as plic-sstc, with only its Sstc
        // provider changed. The other admitted provider must remain untouched.
        sstc::check::<provider::Observed<0>>(&boot, &mut reception.timer);
        assert_eq!(provider::snapshot(1), second);
    },
}
