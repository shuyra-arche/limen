//! Qualify the actual processor topology and local counter for measurement.
use guest::Boot;
use limen_server::metal::chrono::treaty::Clock;

/// Slot zero is the major. Physical identities need not be dense, ordered,
/// or suitable as bit indices. Reject a missing major or ambiguous topology.
fn topology<const N: usize>(major: usize, identities: impl Iterator<Item = u64>) -> [usize; N] {
    assert!(N != 0 && major != usize::MAX);
    let mut processors = [usize::MAX; N];
    processors[0] = major;
    let mut count = 1;
    let mut found_major = false;
    for id in identities {
        let id = usize::try_from(id).unwrap();
        assert_ne!(id, usize::MAX);
        if id == major {
            assert!(!found_major, "duplicate major identity");
            found_major = true;
        } else {
            assert!(count < N, "unexpected processor");
            assert!(!processors[..count].contains(&id), "duplicate processor");
            processors[count] = id;
            count += 1;
        }
    }
    assert!(found_major, "major missing from enabled topology");
    assert_eq!(count, N, "incomplete measurement topology");
    processors
}

/// Keep the real counter owner alive for the complete measurement. The
/// expected processor count comes from the entry's own machine declaration.
/// No time source or processor is synthesized on admission failure.
pub fn observe<const N: usize>(boot: &Boot<'_>, work: impl FnOnce(&Clock, [usize; N])) {
    let major = boot.processor();

    #[cfg(target_arch = "riscv64")]
    {
        use limen_server::metal::chrono::riscv64::{counter::Counter, description::RiscvTimebase};

        let processors = topology(
            major,
            boot.riscv_cpus()
                .candidates()
                .filter(|cpu| cpu.enabled())
                .map(|cpu| cpu.id()),
        );
        let tree = boot.device_tree_description().unwrap();
        let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
        let counter =
            unsafe { Counter::admit::<guest::CounterRegister>(timebase, major as u64) }.unwrap();
        assert_eq!(counter.clock().processor(), major);
        work(counter.clock(), processors);
    }
    #[cfg(target_arch = "aarch64")]
    {
        use limen_server::metal::{
            chrono::aarch64::{counter::VirtualCounter, description::GenericCounter},
            platform::firmware::treaty::psci::starts_with_psci,
            processor::description::aarch64::cpu::Aarch64Cpus,
        };

        uefi_fixture::check_handoff(boot, None);
        let tree = boot.device_tree_description().unwrap();
        let cpus = Aarch64Cpus::read(&tree).unwrap().unwrap();
        assert_eq!(unsafe { cpus.current() }.unwrap().id(), major as u64);
        let processors = topology(
            major,
            cpus.candidates().filter(|cpu| cpu.enabled()).map(|cpu| {
                assert!(cpu.id() == major as u64 || starts_with_psci(cpu.node()).unwrap());
                cpu.id()
            }),
        );
        let description = GenericCounter::describe(&tree).unwrap().unwrap();
        let counter =
            unsafe { VirtualCounter::admit::<guest::CounterRegister>(description, major) }.unwrap();
        assert_eq!(counter.clock().processor(), major);
        work(counter.clock(), processors);
    }
    #[cfg(target_arch = "x86_64")]
    {
        use limen_server::metal::processor::description::x86_64::cpu::X86Cpus;

        uefi_fixture::check_handoff(boot, None);
        let cpus = X86Cpus::read(boot.acpi().unwrap().madt().unwrap());
        let processors = topology(
            major,
            cpus.candidates().filter(|cpu| cpu.enabled()).map(|cpu| {
                assert!(cpus.enabled_local_apic(u8::try_from(cpu.id()).unwrap()));
                cpu.id()
            }),
        );
        // This q35 image owns the original HPET handoff and UC mapping
        // throughout its measurement; no other workload admits it.
        let counter = unsafe { uefi_fixture::q35::hpet(boot) };
        assert_eq!(counter.clock().processor(), major);
        work(counter.clock(), processors);
    }
}
