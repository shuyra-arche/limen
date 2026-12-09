//! A second processor independently confirms each native leaf revision.
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use limen_server::metal::memory::mmu::{
    internal::{Peer, PeerSlots, Usage},
    treaty::TableMaterial,
};
#[cfg(target_arch = "x86_64")]
use limen_server::{
    basis::cell::table::CellPage,
    metal::{
        memory::mmu::{
            internal::{
                OwnedTable,
                x86_64::{context::Controls, installation::admit_root},
            },
            table::{TableId, TableProgress},
        },
        sync::treaty::TurnMode::Fast,
    },
};
#[cfg(target_arch = "aarch64")]
static mut PEERS: PeerSlots<2> = PeerSlots::new();
#[cfg(target_arch = "x86_64")]
static mut PEERS: PeerSlots<1> = PeerSlots::new();
#[cfg(target_arch = "aarch64")]
#[path = "shared_claim.rs"]
pub(crate) mod claim;
#[cfg(target_arch = "aarch64")]
pub(super) use claim::start_claimant;
static mut SLOT: MaybeUninit<Peer> = MaybeUninit::uninit();
static COMMAND: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);
#[cfg(target_arch = "x86_64")]
type Anchor = (&'static OwnedTable<CellPage>, TableId);
#[cfg(target_arch = "x86_64")]
static mut OWNED_SLOT: MaybeUninit<Peer> = MaybeUninit::uninit();
#[cfg(target_arch = "x86_64")]
static OWNED: limen_server::metal::sync::treaty::TurnLock<Option<Anchor>> =
    limen_server::metal::sync::treaty::TurnLock::new(None);

struct Input {
    peer: &'static Peer,
    address: u64,
    original: u64,
    replacement: u64,
}
static INPUT: core::sync::atomic::AtomicPtr<Input> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[cfg(target_arch = "aarch64")]
pub(crate) fn start<M: TableMaterial>(
    root: &mut Usage<'_, '_, M>,
    address: u64,
    original: u64,
    replacement: u64,
) -> &'static Peer {
    // This fixture starts one secondary on this root; the root retains
    // the same original registry for the entire native use.
    supply(root);
    start_direct(root, address, original, replacement)
}

fn supply<M: TableMaterial>(root: &mut Usage<'_, '_, M>) {
    assert!(
        root.supply_peer_slots(unsafe { &mut *(&raw mut PEERS) })
            .is_ok()
    );
}

#[cfg(target_arch = "x86_64")]
pub(crate) fn start_owned<M: TableMaterial>(
    root: &mut Usage<'_, '_, M>,
    address: u64,
    original: u64,
    replacement: u64,
    kernel: Anchor,
) -> &'static Peer {
    supply(root);
    let peer = unsafe { root.share_processor(uefi_fixture::target(), &mut *(&raw mut OWNED_SLOT)) }
        .unwrap();
    OWNED
        .acquire(|slot| assert!(slot.replace(kernel).is_none()))
        .unwrap();
    let input = Input {
        peer,
        address,
        original,
        replacement,
    };
    INPUT.store(core::ptr::from_ref(&input).cast_mut(), Release);
    advance(5);
    assert!(peer.returned());
    start_direct(root, address, original, replacement)
}

fn start_direct<M: TableMaterial>(
    root: &mut Usage<'_, '_, M>,
    address: u64,
    original: u64,
    replacement: u64,
) -> &'static Peer {
    let peer =
        unsafe { root.share_processor(uefi_fixture::target(), &mut *(&raw mut SLOT)) }.unwrap();
    let input = Input {
        peer,
        address,
        original,
        replacement,
    };
    INPUT.store(core::ptr::from_ref(&input).cast_mut(), Release);
    advance(1);
    peer
}

pub(crate) fn advance(n: usize) {
    COMMAND.store(n, Release);
    while DONE.load(Acquire) != n {
        core::hint::spin_loop();
    }
}

pub(super) fn run(cpu: usize) {
    #[cfg(target_arch = "aarch64")]
    use limen_server::metal::memory::mmu::internal::aarch64::installation::admit_inactive_upper as admit;
    #[cfg(target_arch = "x86_64")]
    use limen_server::metal::memory::mmu::internal::x86_64::installation::admit_root as admit;

    #[cfg(target_arch = "x86_64")]
    owned(cpu);
    while COMMAND.load(Acquire) != 1 {
        core::hint::spin_loop();
    }
    let input = unsafe { &*INPUT.load(Acquire) };
    let (peer, address, original, replacement) =
        (input.peer, input.address, input.original, input.replacement);
    let (mut control, _) = unsafe { admit(cpu) }.unwrap();
    let previous = control.current().unwrap();
    let mut installation = unsafe { peer.bind(&mut control) }.unwrap();
    unsafe { installation.install() }.unwrap();
    let read = || unsafe { (address as *const u64).read_volatile() };
    assert_eq!(read(), original);
    DONE.store(1, Release);
    for n in 2..=4 {
        while COMMAND.load(Acquire) != n {
            core::hint::spin_loop();
        }
        if n == 4 {
            assert!(peer.closing());
            unsafe { installation.withdraw() }.unwrap();
        } else {
            assert!(installation.synchronize().unwrap());
            if n == 3 {
                assert_eq!(read(), replacement);
            }
            #[cfg(target_arch = "aarch64")]
            if n == 2 {
                let par: u64;
                unsafe {
                    core::arch::asm!("at s1e1r, {}", "isb", "mrs {}, par_el1", in(reg) address, out(reg) par, options(nostack));
                }
                assert_ne!(par & 1, 0);
            }
        }
        if n < 4 {
            DONE.store(n, Release);
        }
    }
    drop(installation);
    assert_eq!(control.current(), Some(previous));
    limen_server::metal::platform::boot::treaty::write(
        "PASS shared-root peer-native=1 delayed-break=1 replacement-read=1 predecessor-restored=1\n",
    );
    DONE.store(4, Release);
}

#[cfg(target_arch = "x86_64")]
fn owned(cpu: usize) {
    use core::ptr::{self, NonNull};
    while COMMAND.load(Acquire) != 5 {
        core::hint::spin_loop();
    }
    let input = unsafe { &*INPUT.load(Acquire) };
    let (table, id) = OWNED.acquire(Option::take).unwrap().unwrap();
    let (mut control, _) = unsafe { admit_root(cpu) }.unwrap();
    let boot = unsafe { Controls::current() };
    let original = NonNull::new(ptr::with_exposed_provenance_mut(boot.cr3)).unwrap();
    let mut kernel =
        unsafe { Usage::prepare_shared(table, id, &mut control, original, 0, Fast) }.unwrap();
    unsafe { kernel.install() }.unwrap();
    let k = unsafe { Controls::current() };
    assert_ne!(k, boot);
    unsafe { input.peer.verify_owned_is_not_boot(&mut kernel) };
    let mut loan = unsafe { input.peer.bind_over(&mut kernel) }.unwrap();
    assert_eq!(unsafe { Controls::current() }, k);
    unsafe { loan.install() }.unwrap();
    let t = unsafe { Controls::current() };
    assert_ne!(t.cr3, k.cr3);
    assert_ne!(t.cr3, boot.cr3);
    assert_eq!(t, Controls { cr3: t.cr3, ..k });
    let pointer = ptr::with_exposed_provenance::<u64>(input.address as usize);
    assert_eq!(unsafe { pointer.read_volatile() }, input.original);
    unsafe { loan.withdraw() }.unwrap();
    assert!(input.peer.returned());
    assert_eq!(unsafe { Controls::current() }, k);
    drop(loan);
    unsafe { kernel.restore() }.unwrap();
    assert_eq!(unsafe { Controls::current() }, boot);
    assert!((0..16).any(|_| unsafe { kernel.advance_retirement(Fast) }.unwrap() == TableProgress::Complete));
    limen_server::metal::platform::boot::treaty::write(
        "PASS owned x86 peer: direct Boot claim refused, exact inherited branch authorized, native K/T/K and Boot restored\n",
    );
    DONE.store(5, Release);
}
