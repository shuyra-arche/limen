//! Native RV64 admission must reject live control state without consuming material.

use core::arch::asm;
use guest::execution::Resident;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::continuation::KernelBinding;
use limen_server::cross::occupancy::Error as OccupancyError;

use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::participation::establishment;
use limen_server::metal::processor::treaty::DispatchError;
use limen_server::metal::processor::treaty::RuntimeEntry;
use limen_server::{
    basis::{
        room::{Admissions, Occupancy, Participants},
        unit::{Stacks, UnitRecord},
    },
    entry::boot::Boot,
    metal::processor::treaty::Dispatchers,
};

pub(super) fn reject_constructor(
    boot: &mut Boot<'_>,
    stacks: &'static mut Stacks,
    records: &'static mut [UnitRecord<KernelBinding>],
    admissions: &'static mut Admissions<2>,
    participants: &'static mut Participants<1>,
    dispatchers: &'static mut Dispatchers<Occupancy, 1>,
) -> establishment::EstablishFailure<2, 1> {
    let major = boot.processor();
    let device_tree = boot.device_tree();
    let stack_address = core::ptr::from_mut(&mut *stacks);
    let record_address = records.as_ptr();
    let admissions_address = core::ptr::from_mut(&mut *admissions);
    let participants_address = core::ptr::from_mut(&mut *participants);
    let dispatcher_address = core::ptr::from_mut(&mut *dispatchers);
    let admitted = boot.take_major().expect("original native major relation");
    assert!(boot.take_major().is_none());
    // Individual interrupt sources remain masked. SIE makes the execution
    // environment unsupported before the constructor binds the stack supply.
    unsafe { asm!("csrsi sstatus, 2", options(nostack)) };
    let rejected = establishment::establish(
        admitted,
        KernelProfile::Direct,
        stacks,
        records,
        admissions,
        participants,
        dispatchers,
    );
    unsafe { asm!("csrci sstatus, 2", options(nostack)) };
    let Err(failure) = rejected else {
        panic!("execution admitted with interrupts enabled");
    };
    assert_eq!(failure.reason, establishment::EstablishError::Unsupported);
    assert_eq!(boot.processor(), major);
    assert_eq!(boot.device_tree(), device_tree);
    assert!(core::ptr::eq(failure.stacks, stack_address));
    assert!(core::ptr::eq(failure.records.as_ptr(), record_address));
    assert!(core::ptr::eq(failure.admissions, admissions_address));
    assert!(core::ptr::eq(failure.participants, participants_address));
    assert!(core::ptr::eq(failure.dispatchers, dispatcher_address));
    failure
}

pub(super) fn reject_runtime<T>(execution: &'static Resident, entry: &'static RuntimeEntry<T>) {
    unsafe { asm!("csrsi sstatus, 2", options(nostack)) };
    assert_eq!(
        unsafe { execution.dispatchers.run(entry) },
        Err(DispatchError::Unsupported)
    );
    unsafe { asm!("csrci sstatus, 2", options(nostack)) };
}

pub(super) fn reject_dispatch(execution: &'static Resident) {
    // The firmware handoff left every interrupt source masked. Change only
    // SIE to make the trusted entry reject this attempt before Occupy.
    unsafe { asm!("csrsi sstatus, 2", options(nostack)) };
    let rejected = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    );
    unsafe { asm!("csrci sstatus, 2", options(nostack)) };
    assert_eq!(rejected, Err(OccupancyError::Unsupported));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));

    // Change only the actual FS field: the integer-only kernel target
    // executes no FP instructions, so no extended state is consumed.
    let mut observed: usize;
    unsafe {
        asm!(
            "csrs sstatus, {initial}",
            "csrr {observed}, sstatus",
            initial = in(reg) 1usize << 13,
            observed = out(reg) observed,
            options(nostack),
        );
    }
    let rejected = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    );
    unsafe { asm!("csrc sstatus, {}", in(reg) 3usize << 13, options(nostack)) };
    assert_ne!(observed & (3 << 13), 0, "QEMU exposes the actual FS field");
    assert_eq!(rejected, Err(OccupancyError::Unsupported));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));

    // Global SIE is still off. A single locally enabled source is a
    // different admission failure and must not be mistaken for global SIE.
    unsafe {
        asm!(
            "csrs sie, {timer}",
            "csrr {observed}, sie",
            timer = in(reg) 1usize << 5,
            observed = out(reg) observed,
            options(nostack),
        );
    }
    let rejected = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    );
    unsafe { asm!("csrc sie, {}", in(reg) 1usize << 5, options(nostack)) };
    assert_ne!(observed & (1 << 5), 0);
    assert_eq!(rejected, Err(OccupancyError::Unsupported));
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    limen_server::metal::platform::boot::treaty::write(
        "PASS native-control fs=1 source-mask=1 restored=1\n",
    );
}
