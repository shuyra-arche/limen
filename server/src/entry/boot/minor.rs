//! A peer receives its exact identity and ordinary dispatcher only.
use super::Platform;
use crate::{cross::participation, units::dispatch::Dispatch};
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool,
        Ordering::{Acquire, Release},
    },
};
use metal::processor::treaty::{self, ProcessorId, RuntimeEntry};

pub(super) struct Peer {
    id: ProcessorId,
    dispatch: Dispatch,
    resident: AtomicBool,
    released: AtomicBool,
}
static mut ENTRY: MaybeUninit<RuntimeEntry<Peer>> = MaybeUninit::uninit();

pub(super) fn publish(id: ProcessorId, dispatch: Dispatch) -> &'static RuntimeEntry<Peer> {
    // The only writer owns the installation. Native start publishes it.
    unsafe {
        (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
            arrive,
            Peer {
                id,
                dispatch,
                resident: AtomicBool::new(false),
                released: AtomicBool::new(false),
            },
        ))
    }
}

impl Peer {
    pub(super) fn wait(&self, time: fn() -> u64, frequency: u64) {
        let start = time();
        let timeout = frequency.saturating_mul(10);
        while !self.resident.load(Acquire) {
            assert!(
                time().wrapping_sub(start) < timeout,
                "Minor did not reach its dispatcher"
            );
            core::hint::spin_loop();
        }
    }

    pub(super) fn release(&self) {
        self.released.store(true, Release);
    }
}

pub(super) fn enter<P: Platform>(processor: usize, argument: usize) -> ! {
    assert_eq!(argument, (&raw const ENTRY).addr());
    let entry = unsafe { (&*(&raw const ENTRY)).assume_init_ref() };
    let peer = entry.input();
    assert_eq!(processor, peer.id.get());
    assert_eq!(treaty::try_current_processor(), Some(peer.id));
    unsafe { P::install_minor(processor) };
    unsafe { peer.dispatch.set.run(entry) }.unwrap()
}

fn arrive(peer: &'static Peer) -> ! {
    let dispatch = peer.dispatch;
    assert_eq!(dispatch.set.resident_processor().unwrap(), peer.id);
    peer.resident.store(true, Release);
    while !peer.released.load(Acquire) {
        core::hint::spin_loop();
    }
    participation::attach(dispatch.room, dispatch.set).expect("minor Attach");
    dispatch.run()
}
