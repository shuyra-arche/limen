//! A real third PE holds an unpublished installation through the Break wave.
use core::{
    mem::MaybeUninit,
    ptr,
    sync::atomic::{
        AtomicBool, AtomicPtr, AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use guest::LocalStorage;
use {
    limen_server::{entry::boot::Boot, utils::sync::treaty::Supply},
    metal::{
        firmware::treaty::psci::starts_with_psci,
        memory::mmu::{
            internal::{
                Peer, Usage,
                aarch64::{context::Controls, installation::admit_inactive_upper},
            },
            treaty::{SwitchError, TableMaterial},
        },
        processor::{
            description::aarch64::cpu::Aarch64Cpus,
            treaty::{LaunchRecord, Stack, Startup},
        },
    },
};

static STACK: Stack<{ 64 * 1024 }> = Stack::new();
static LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&STACK, &LOCAL);
static CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static READY: AtomicBool = AtomicBool::new(false);
static OFFER: AtomicPtr<Peer> = AtomicPtr::new(ptr::null_mut());
static CLAIMED: AtomicBool = AtomicBool::new(false);
static RETURNED: AtomicBool = AtomicBool::new(false);
static mut SLOT: MaybeUninit<Peer> = MaybeUninit::uninit();

pub(in super::super) fn start_claimant(boot: &Boot<'_>, startup: &mut Startup) {
    let tree = boot.device_tree_description().unwrap();
    let cpus = Aarch64Cpus::read(&tree).unwrap().unwrap();
    let cpu = cpus
        .candidates()
        .filter(|node| node.enabled() && starts_with_psci(node.node()).unwrap())
        .map(|node| usize::try_from(node.id()).unwrap())
        .find(|&cpu| cpu != boot.processor() && cpu != uefi_fixture::target())
        .expect("independent firmware-described claimant");
    let stack = MINOR.stack_range();
    assert!(
        boot.image()
            .covers(uefi_fixture::extent(stack.start as u64, stack.end as u64))
    );
    assert!(boot.stack_range().end <= stack.start || stack.end <= boot.stack_range().start);
    let Startup::Psci(psci) = startup;
    unsafe { psci.verify_affinity(cpu, false) }.unwrap();
    CPU.store(cpu, Release);
    unsafe { MINOR.start(cpu, claimant, 0, startup) }.unwrap();
    wait(|| READY.load(Acquire));
    uefi_fixture::inspect_started(startup, cpu);
}

pub(crate) fn hold<M: TableMaterial>(root: &mut Usage<'_, '_, M>) -> &'static Peer {
    let cpu = CPU.load(Acquire);
    assert_ne!(cpu, usize::MAX);
    let peer = unsafe { root.share_processor(cpu, &mut *(&raw mut SLOT)) }.unwrap();
    OFFER.store(ptr::from_ref(peer).cast_mut(), Release);
    wait(|| CLAIMED.load(Acquire));
    assert!(!peer.returned());
    peer
}

pub(crate) fn close(peer: &Peer) {
    assert!(ptr::eq(OFFER.load(Acquire).cast_const(), peer));
    peer.close();
    wait(|| RETURNED.load(Acquire));
    assert!(peer.returned());
}

fn wait(mut ready: impl FnMut() -> bool) {
    for _ in 0..100_000_000 {
        if ready() {
            return;
        }
        core::hint::spin_loop();
    }
    panic!("third-processor claim did not advance");
}

fn claimant(cpu: usize, _: usize) -> ! {
    assert_eq!(cpu, CPU.load(Acquire));
    assert_eq!(cpu, uefi_fixture::processor());
    let stack: usize;
    unsafe { core::arch::asm!("mov {}, sp", out(reg) stack, options(nostack, nomem)) };
    assert!(MINOR.ready() && MINOR.stack_range().contains(&stack));
    let (mut control, _) = unsafe { admit_inactive_upper(cpu) }.unwrap();
    let previous = control.current().unwrap();
    let before = unsafe { Controls::current() };
    assert_eq!(before.ttbr1, 0);
    READY.store(true, Release);
    let mut offered = ptr::null_mut();
    wait(|| {
        offered = OFFER.load(Acquire);
        !offered.is_null()
    });
    let peer = unsafe { &*offered };
    let mut installation = unsafe { peer.bind(&mut control) }.unwrap();
    CLAIMED.store(true, Release);
    wait(|| peer.closing());
    assert!(!peer.returned());
    assert_eq!(unsafe { installation.install() }, Err(SwitchError::Current));
    assert_eq!(unsafe { Controls::current() }, before);
    unsafe { installation.withdraw() }.unwrap();
    assert!(peer.returned());
    drop(installation);
    assert_eq!(control.current(), Some(previous));
    assert_eq!(unsafe { Controls::current() }, before);
    RETURNED.store(true, Release);
    loop {
        core::hint::spin_loop();
    }
}
