//! Measure complete Submit / unstarted withdrawal pairs on the original Major.
//! The other admissions remain Ready; no Unit executes or owns a machine use.

use core::hint::black_box;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};

use guest::{Boot, bench, execution::Resident};
use {
    limen_server::basis::{
        room::{AdmissionId, Admissions, Occupancy, Participants},
        unit::{End, KernelProfile, Stacks, UnitId, UnitRecord},
    },
    metal::{chrono::treaty::Clock, processor::treaty::Dispatchers},
};

const CAPACITY: usize = 32;
const WARMUP: usize = 256;
const ITERATIONS: usize = 2048;
const SAMPLES: usize = 9;

static mut STACKS: Stacks<CAPACITY> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; CAPACITY] = [const { Stack::new() }; CAPACITY];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; CAPACITY] = [const { UnitRecord::EMPTY }; CAPACITY];
static mut ADMISSIONS: Admissions<CAPACITY> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};

pub struct Workload {
    resident: Resident,
    units: [UnitId; CAPACITY],
}

fn unentered(_: &mut Current) -> u64 {
    panic!("admission measurement must not enter a Unit")
}

impl Workload {
    pub fn prepare(boot: &mut Boot<'_>) -> Self {
        // This one-shot image owns all original supplies. No execution is
        // admitted to a processor; the Major retains its settlement nodes.
        let resident = Resident::new(
            boot.take_major().expect("original Major"),
            boot.terminal(),
            KernelProfile::Direct,
            unsafe { &mut *(&raw mut STACKS) },
            unsafe { &mut *(&raw mut RECORDS) },
            unsafe { &mut *(&raw mut ADMISSIONS) },
            unsafe { &mut *(&raw mut PARTICIPANTS) },
            unsafe { &mut *(&raw mut DISPATCHERS) },
        )
        .map_err(|failure| failure.reason)
        .expect("resident admission supply");
        let units = core::array::from_fn(|_| {
            unsafe { limen_server::cross::founding::create(&resident.units, unentered) }.unwrap()
        });
        Self { resident, units }
    }

    pub fn measure(self, clock: &Clock) {
        let mut held: [Option<AdmissionId>; CAPACITY - 1] = [None; CAPACITY - 1];
        let target = self.units[CAPACITY - 1];
        let resident = &self.resident;
        let submit = |unit| admission::submit(&resident.units, &resident.room, unit).unwrap();
        let withdraw = |unit, admission| {
            resident.room.withdraw_unstarted(unit, admission).unwrap();
        };
        let pair = || {
            let admission = submit(black_box(target));
            withdraw(target, black_box(admission));
        };

        // Keep supply capacity, target Unit, processor and operation pair
        // fixed. Only the number of existing Ready admissions changes.
        let elapsed = [0, 7, CAPACITY - 1].map(|fill| {
            for (slot, &unit) in held.iter_mut().zip(&self.units).take(fill) {
                if slot.is_none() {
                    *slot = Some(submit(unit));
                }
            }
            for _ in 0..WARMUP {
                pair();
            }
            core::array::from_fn::<_, SAMPLES, _>(|_| {
                bench::measure(clock, || {
                    for _ in 0..ITERATIONS {
                        pair();
                    }
                })
            })
        });

        // Return the original admissions, then settle and reap every Unit.
        // Cleanup is not part of the timed pair.
        for (slot, &unit) in held.into_iter().zip(&self.units) {
            withdraw(unit, slot.expect("final fill retains admission"));
        }
        for unit in self.units {
            ending::stop_dormant(&resident.units, &resident.room, unit).unwrap();
            ending::finish_end(&resident.units, &resident.room, unit).unwrap();
            assert_eq!(resident.units.reap(unit), Ok(End::Cancelled));
        }

        let series = core::array::from_fn::<_, 3, _>(|index| bench::Series {
            name: ["admission-pair-0", "admission-pair-7", "admission-pair-31"][index],
            participants: 1,
            warmup_iterations: WARMUP,
            iterations: ITERATIONS,
            elapsed_ns: &elapsed[index],
        });
        bench::report(clock, &series);
    }
}
