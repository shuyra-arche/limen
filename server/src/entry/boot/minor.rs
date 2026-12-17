//! The frozen launch directory is indexed by compact Slot, never by CPU ID.
use super::Platform;
use crate::{cross::participation, units::dispatch::Dispatch};
use core::sync::atomic::{
    AtomicBool, AtomicU8,
    Ordering::{AcqRel, Acquire, Release},
};
use metal::processor::treaty::{self, LaunchRecord, ProcessorId, RuntimeEntry};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Delivery {
    Accepted,
    Unknown,
    Refused,
}

struct Arrival(AtomicU8);
impl Arrival {
    const WAITING: u8 = 0;
    const ENTERING: u8 = 1;
    const RESIDENT: u8 = 2;
    const REFUSED: u8 = 3;
    const fn new() -> Self {
        Self(AtomicU8::new(Self::WAITING))
    }
    fn enter(&self) -> bool {
        self.0
            .compare_exchange(Self::WAITING, Self::ENTERING, AcqRel, Acquire)
            .is_ok()
    }
    fn record(&self, delivery: Delivery) {
        // Even an uncertain wake may already have entered. Never reset it.
        if delivery == Delivery::Refused {
            self.0
                .compare_exchange(Self::WAITING, Self::REFUSED, AcqRel, Acquire)
                .expect("contradictory wake refusal");
        }
    }
    fn resident(&self) {
        self.0
            .compare_exchange(Self::ENTERING, Self::RESIDENT, AcqRel, Acquire)
            .expect("original entry");
    }
    fn ready(&self, required: bool) -> Option<bool> {
        match self.0.load(Acquire) {
            Self::RESIDENT => Some(true),
            _ if !required => Some(true),
            Self::REFUSED => Some(false),
            _ => None,
        }
    }
}

/// Server directory entry for one peer. It borrows the Metal launch record
/// and tracks arrival and release separately, including arrivals after Seal.
pub struct Launch {
    pub(super) id: ProcessorId,
    pub(super) record: &'static LaunchRecord,
    required: bool,
    entry: Option<RuntimeEntry<Peer>>,
}
struct Peer {
    id: ProcessorId,
    dispatch: Dispatch,
    arrival: Arrival,
    released: AtomicBool,
}
static mut ENTRIES: &'static [Launch] = &[];

/// The sole Major initializes the entire directory before the first native
/// wake. Its publication barrier also covers this immutable slice.
pub(super) unsafe fn publish(
    launches: &'static mut [Launch],
    dispatch: Dispatch,
) -> &'static [Launch] {
    for launch in launches.iter_mut() {
        assert!(launch.entry.is_none());
        launch.entry = Some(RuntimeEntry::new(
            arrive,
            Peer {
                id: launch.id,
                dispatch,
                arrival: Arrival::new(),
                released: AtomicBool::new(false),
            },
        ));
    }
    unsafe { ENTRIES = launches };
    launches
}
impl Launch {
    /// The image may omit a required wake only when every promised service,
    /// including stop and recovery, can run without this processor.
    pub const fn new(id: ProcessorId, record: &'static LaunchRecord, required: bool) -> Self {
        Self {
            id,
            record,
            required,
            entry: None,
        }
    }
    fn peer(&self) -> &Peer {
        self.entry.as_ref().unwrap().input()
    }
    pub(super) fn argument(&self) -> usize {
        core::ptr::from_ref(self.entry.as_ref().unwrap()).expose_provenance()
    }
    pub(super) fn record_delivery(&self, delivery: Delivery) {
        self.peer().arrival.record(delivery);
    }
    pub(super) fn wait(&self, time: fn() -> u64, frequency: u64) {
        let start = time();
        loop {
            match self.peer().arrival.ready(self.required) {
                Some(true) => return,
                Some(false) => panic!("required Minor refused"),
                None => assert!(
                    time().wrapping_sub(start) < frequency.saturating_mul(10),
                    "required Minor timeout"
                ),
            }
            core::hint::spin_loop();
        }
    }
    pub(super) fn release(&self) {
        self.peer().released.store(true, Release);
    }
}

pub(super) fn enter<P: Platform<B>, const B: usize>(processor: usize, argument: usize) -> ! {
    let entries = unsafe { ENTRIES };
    let launch = entries
        .iter()
        .find(|l| l.id.get() == processor && l.argument() == argument)
        .expect("original launch");
    assert_eq!(treaty::try_current_processor(), Some(launch.id));
    let entry = launch.entry.as_ref().unwrap();
    let peer = entry.input();
    assert!(peer.arrival.enter());
    unsafe { P::install_minor(processor) };
    unsafe { peer.dispatch.set.run(entry) }.unwrap()
}
fn arrive(peer: &'static Peer) -> ! {
    let dispatch = peer.dispatch;
    assert_eq!(dispatch.set.resident_processor().unwrap(), peer.id);
    peer.arrival.resident();
    while !peer.released.load(Acquire) {
        core::hint::spin_loop();
    }
    participation::attach(dispatch.room, dispatch.set).expect("minor Attach");
    dispatch.run(None, None)
}

#[cfg(test)]
#[path = "../../../tests/entry/boot/arrival.rs"]
mod tests;
