//! Retain each actual minor launch until entry is witnessed. Only then may
//! the machine's reusable startup materials be used for the next processor.
use core::{
    fmt::Write,
    hint::spin_loop,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use guest::{Boot, LocalStorage};
#[cfg(not(target_arch = "x86_64"))]
use metal::processor::treaty::Startup;
#[cfg(target_arch = "x86_64")]
use metal_x86_64::interrupt::apic::Startup;
use {
    limen_server::utils::sync::treaty::Supply,
    metal::{
        boot::treaty::console,
        processor::treaty::{LaunchRecord, Stack},
    },
};

use super::{BATCH, PEERS, PROCESSORS};

static STACKS: [Stack<{ 32 * 1024 }>; PEERS] = [const { Stack::new() }; PEERS];
static LOCALS: [LocalStorage<5>; PEERS] = [const { LocalStorage::with_idle(Supply::new()) }; PEERS];
static MINORS: [LaunchRecord; PEERS] = [
    LaunchRecord::new(&STACKS[0], &LOCALS[0]),
    LaunchRecord::new(&STACKS[1], &LOCALS[1]),
    LaunchRecord::new(&STACKS[2], &LOCALS[2]),
];
static JOINED: [AtomicUsize; PEERS] = [const { AtomicUsize::new(usize::MAX) }; PEERS];

fn minor(processor: usize, slot: usize) -> ! {
    assert!((1..PROCESSORS).contains(&slot));
    let index = slot - 1;
    assert!(MINORS[index].ready());
    JOINED[index]
        .compare_exchange(usize::MAX, processor, Release, Relaxed)
        .expect("duplicate minor entry");
    BATCH.minor(slot)
}

pub(super) fn launch(boot: &Boot<'_>, processors: [usize; PROCESSORS]) {
    assert_eq!(processors[0], boot.processor());

    #[cfg(target_arch = "riscv64")]
    let mut startup = Startup::Sbi(
        boot.sbi_services()
            .hart_state_management()
            .unwrap()
            .unwrap(),
    );
    #[cfg(target_arch = "aarch64")]
    let mut startup = {
        use metal::firmware::treaty::psci::PsciDescription;

        let tree = boot.device_tree_description().unwrap();
        let description = PsciDescription::read(&tree).unwrap().unwrap();
        let psci = unsafe { description.verify::<guest::PsciTransport>() }.unwrap();
        unsafe { psci.verify_affinity(processors[0], true) }.unwrap();
        Startup::Psci(psci)
    };
    #[cfg(target_arch = "x86_64")]
    let mut startup: Startup =
        uefi_fixture::inspect(boot, &uefi_fixture::check_handoff(boot, None));

    for (index, &processor) in processors[1..].iter().enumerate() {
        #[cfg(target_arch = "aarch64")]
        {
            let Startup::Psci(psci) = &startup;
            unsafe { psci.verify_affinity(processor, false) }.unwrap();
        }

        // The resident record, stack and local supply are exclusive to
        // this slot. The next launch cannot rewrite the x86 SIPI page
        // before the previous processor has left it and joined.
        unsafe { MINORS[index].start(processor, minor, index + 1, &mut startup) }.unwrap();
        let joined = loop {
            let actual = JOINED[index].load(Acquire);
            if actual != usize::MAX {
                break actual;
            }
            spin_loop();
        };
        assert_eq!(joined, processor);
        assert!(MINORS[index].ready());

        #[cfg(target_os = "uefi")]
        uefi_fixture::inspect_started(&startup, processor);
        writeln!(
            console().expect("benchmark startup channel"),
            "BENCH minor slot={} processor={}",
            index + 1,
            joined
        )
        .unwrap();
    }
}
