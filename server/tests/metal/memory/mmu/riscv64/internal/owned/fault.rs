//! Take native page faults on the second Hart with its own installed root.
use super::*;
use core::arch::naked_asm;
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::unit::{End, ExecutionCause, ExecutionFault, FaultReason},
    cross::execution::{self as handoff},
    metal::processor::treaty::PageFaultCause,
};
unsafe extern "C" {
    static n14_read_fault: u8;
    static n14_read_end: u8;
    static n14_write_fault: u8;
    static n14_write_end: u8;
}

#[unsafe(naked)]
unsafe extern "C" fn read(address: u64) -> u64 {
    naked_asm!(
        ".global n14_read_fault",
        "n14_read_fault: ld a0,0(a0)",
        ".global n14_read_end",
        "n14_read_end: ret"
    );
}
#[unsafe(naked)]
unsafe extern "C" fn write(address: u64) -> u64 {
    naked_asm!(
        ".global n14_write_fault",
        "n14_write_fault: sd zero,0(a0)",
        ".global n14_write_end",
        "n14_write_end: ret"
    );
}
fn missing(current: &mut Current) -> u64 {
    unsafe {
        current
            .allow_page_fault_in(
                (&raw const n14_read_fault).addr()..(&raw const n14_read_end).addr(),
            )
            .unwrap();
        read(ALIAS + 4 * PAGE + 16)
    }
}
fn denied(current: &mut Current) -> u64 {
    unsafe {
        current
            .allow_page_fault_in(
                (&raw const n14_write_fault).addr()..(&raw const n14_write_end).addr(),
            )
            .unwrap();
        write(ALIAS)
    }
}
pub(super) fn check(
    exec: &'static Resident,
    slot: &limen_server::cross::mapping::internal::ContextSlot,
    context: nest::ContextId,
    permit: pend::HoldingAccess<nest::ContextPermit>,
) {
    for (entry, cause, address, pc) in [
        (
            missing as fn(&mut Current) -> u64,
            PageFaultCause::Load,
            ALIAS + 4 * PAGE + 16,
            (&raw const n14_read_fault).addr(),
        ),
        (
            denied,
            PageFaultCause::Store,
            ALIAS,
            (&raw const n14_write_fault).addr(),
        ),
    ] {
        let unit = unsafe {
            limen_server::cross::founding::create_with_context_permit(
                &exec.units,
                entry,
                slot.execution_binding(context).unwrap(),
                permit,
                None,
            )
        }
        .unwrap();
        admission::submit(&exec.units, &exec.room, unit).unwrap();
        let leave =
            occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
                .unwrap()
                .unwrap();
        assert_eq!(leave.unit(), unit);
        let failure = exec.dispatchers.pending_page_fault(leave).unwrap().unwrap();
        assert_eq!(failure.cause, cause);
        assert_eq!(failure.pc.get(), pc as u64);
        assert_eq!(failure.address.get(), address);
        assert_eq!(failure.satp, Context::current().unwrap().bits());
        assert_eq!(failure.processor.get(), leave.processor());
        assert_eq!(exec.units.context(unit), Ok(Some(context)));
        assert!(
            occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, leave).is_err()
        );
        handoff::end_page_fault(&exec.units, &exec.room, &exec.dispatchers, leave).unwrap();
        ending::finish_end(&exec.units, &exec.room, unit).unwrap();
        assert_eq!(
            exec.units.reap(unit),
            Ok(End::Faulted(ExecutionFault {
                instruction: None,
                cause: ExecutionCause::Page,
                reason: FaultReason::NoRecoveryPath
            }))
        );
        assert_eq!(exec.dispatchers.pending_page_fault(leave).unwrap(), None);
    }
    limen_server::metal::platform::boot::treaty::write(
        "PASS native-unit-fault load=1 denied-store=1 exact-pc=1 exact-stval=1 original-occupancy=1 retained-leave=1\n",
    );
}
