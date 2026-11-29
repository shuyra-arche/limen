//! Real machine qualification shared by the independent local workloads.
use guest::{Boot, platform::Platform};
use kernel::metal::chrono::treaty::Clock;

pub const LOCAL: Platform = Platform::native(1);

/// Keep the actual counter owner alive for the complete local measurement.
/// A failed or absent admission fails the guest; no substitute frequency.
pub fn local(boot: &Boot<'_>, work: impl FnOnce(&Clock)) {
    #[cfg(target_arch = "riscv64")]
    {
        use kernel::metal::chrono::riscv64::{counter::Counter, description::RiscvTimebase};

        let cpus = boot.riscv_cpus();
        assert_eq!(
            cpus.candidates().filter(|cpu| cpu.enabled()).count(),
            usize::from(LOCAL.processors)
        );
        assert!(cpus.cpu(boot.processor() as u64).unwrap().enabled());
        let tree = boot.device_tree_description().unwrap();
        let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
        let counter = unsafe { Counter::admit(timebase, boot.processor() as u64) }.unwrap();
        work(counter.clock());
    }
    #[cfg(target_arch = "aarch64")]
    {
        use kernel::metal::{
            chrono::aarch64::{counter::VirtualCounter, description::GenericCounter},
            processor::description::aarch64::cpu::Aarch64Cpus,
        };

        uefi_fixture::check_handoff(boot, None);
        let tree = boot.device_tree_description().unwrap();
        let cpus = Aarch64Cpus::read(&tree).unwrap().unwrap();
        assert_eq!(
            cpus.candidates().filter(|cpu| cpu.enabled()).count(),
            usize::from(LOCAL.processors)
        );
        assert_eq!(
            unsafe { cpus.current() }.unwrap().id(),
            boot.processor() as u64
        );
        let description = GenericCounter::describe(&tree).unwrap().unwrap();
        let counter = unsafe { VirtualCounter::admit(description, boot.processor()) }.unwrap();
        work(counter.clock());
    }
    #[cfg(target_arch = "x86_64")]
    {
        use kernel::metal::processor::description::x86_64::cpu::X86Cpus;

        uefi_fixture::check_handoff(boot, None);
        let cpus = X86Cpus::read(boot.acpi().unwrap().madt().unwrap());
        assert_eq!(
            cpus.candidates().filter(|cpu| cpu.enabled()).count(),
            usize::from(LOCAL.processors)
        );
        assert!(cpus.enabled_local_apic(u8::try_from(boot.processor()).unwrap()));
        // The dedicated q35 image retains the original exclusive HPET
        // handoff and UC mapping; no other workload owns it in this boot.
        let counter = unsafe { uefi_fixture::q35::hpet(boot) };
        work(counter.clock());
    }
}
