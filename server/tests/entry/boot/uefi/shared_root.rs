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
static mut PEERS: PeerSlots<1> = PeerSlots::new();
static mut SLOT: MaybeUninit<Peer> = MaybeUninit::uninit();
static COMMAND: AtomicUsize = AtomicUsize::new(0);
static DONE: AtomicUsize = AtomicUsize::new(0);
struct Input {
    peer: &'static Peer,
    address: u64,
    original: u64,
    replacement: u64,
}
static INPUT: core::sync::atomic::AtomicPtr<Input> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

pub(crate) fn start<M: TableMaterial>(
    root: &mut Usage<'_, '_, M>,
    address: u64,
    original: u64,
    replacement: u64,
) -> &'static Peer {
    // This fixture starts one secondary on this root; the root retains
    // the same original registry for the entire native use.
    assert!(
        root.supply_peer_slots(unsafe { &mut *(&raw mut PEERS) })
            .is_ok()
    );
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
