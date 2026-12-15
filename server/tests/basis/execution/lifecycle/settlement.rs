//! Permanent node supply at execution establishment and before Attach.

use limen_server::cross::continuation::KernelBinding;
use limen_server::cross::continuation::ending;
use limen_server::cross::participation;
use limen_server::cross::participation::Error as ParticipationError;
use limen_server::cross::participation::establishment;
use {
    limen_server::{
        basis::{
            cage::CageStorage,
            room::{Admissions, Occupancy, Participants},
            unit::{End, KernelProfile, Stacks, UnitRecord},
        },
        entry::boot::Boot,
        utils::sync::treaty::turn_capacity,
    },
    metal::processor::treaty::Dispatchers,
};

#[cfg(target_arch = "aarch64")]
pub const NODES: usize = 2;
#[cfg(target_arch = "riscv64")]
pub const NODES: usize = 3;
#[cfg(target_arch = "x86_64")]
pub const NODES: usize = 4;

static mut STACKS: Stacks = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; 2] = [const { Stack::new() }; 2];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 1] = [UnitRecord::EMPTY];
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static CAGE: CageStorage = CageStorage::new();

fn rejected(
    result: Result<
        (
            limen_server::cross::continuation::UnitPool,
            limen_server::basis::room::Room,
            metal::processor::treaty::DispatchSet<Occupancy>,
        ),
        establishment::EstablishFailure<1, 1>,
    >,
) -> establishment::EstablishFailure<1, 1> {
    let Err(failure) = result else {
        panic!("under-supplied execution published");
    };
    assert_eq!(
        failure.reason,
        establishment::EstablishError::SettlementSupply
    );
    failure
}

pub fn check(mut boot: Boot<'_>) {
    assert_eq!(turn_capacity(), Some(NODES));
    // The image supplies each of these locations exclusively once. After
    // rejection the original locations are still owned by the caller.
    let nested = establishment::establish(
        boot.take_major().expect("original major"),
        KernelProfile::Context,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    );
    if NODES == 4 {
        let (_units, room, dispatchers) = nested.map_err(|failure| failure.reason).unwrap();
        assert_eq!(
            participation::attach(&room, &dispatchers),
            Err(ParticipationError::Unsupported),
        );
        return;
    }
    let failure = rejected(nested);
    let direct = establishment::establish(
        failure.major,
        KernelProfile::Direct,
        failure.stacks,
        failure.records,
        failure.admissions,
        failure.participants,
        failure.dispatchers,
    );
    if NODES == 2 {
        let failure = rejected(direct);
        assert!(core::ptr::eq(failure.stacks, &raw const STACKS));
        assert!(core::ptr::eq(
            failure.records.as_ptr(),
            (&raw const RECORDS).cast()
        ));
        assert!(core::ptr::eq(failure.admissions, &raw const ADMISSIONS));
        assert!(core::ptr::eq(failure.participants, &raw const PARTICIPANTS));
        assert!(core::ptr::eq(failure.dispatchers, &raw const DISPATCHERS));
        return;
    }

    let (units, room, dispatchers) = direct.map_err(|failure| failure.reason).unwrap();
    let cage = CAGE.create().unwrap();
    let reference = cage.reference();
    let unit = unsafe {
        limen_server::cross::founding::create_in_cage(
            &units,
            |_| panic!("dormant Unit entered"),
            reference,
        )
    }
    .unwrap();
    assert_eq!(reference.counts(), Ok((1, 0)));
    assert_eq!(
        participation::attach(&room, &dispatchers),
        Err(ParticipationError::Unsupported),
    );
    ending::stop_dormant(&units, &room, unit).unwrap();
    ending::finish_end(&units, &room, unit).unwrap();
    ending::finish_end(&units, &room, unit).unwrap();
    assert_eq!(reference.counts(), Ok((0, 0)));
    assert_eq!(units.reap(unit), Ok(End::Cancelled));
}
