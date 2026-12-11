//! The exclusive local xAPIC mapping and mechanism admission.

use limen_treaty::model::Alignment;

use crate::metal::{
    memory::access::treaty::register::RegisterWindow, platform::description::acpi::Madt,
};

pub mod launch;
mod registers;
use registers::{Base, DESTINATION_SHIFT, ID, Icr, PAGE, VERSION, integrated};

#[cfg(all(limen_target, target_arch = "x86_64"))]
#[doc(hidden)]
pub use metal::interrupt::xapic::RegisterOperations;

/// Select the local xAPIC register operations before firmware handoff.
#[cfg(all(limen_target, target_arch = "x86_64"))]
#[macro_export]
macro_rules! limen_xapic_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_XAPIC_REGISTERS:
            $crate::metal::interrupt::x86_64::internal::apic::RegisterOperations =
            $crate::metal::interrupt::x86_64::internal::apic::RegisterOperations::new::<$registers>(
            );
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Scope,
    Busy,
    Unconfirmed,
}

/// Fresh facts from the actual ordinary local CPU environment.
struct Observation {
    bits: u64,
    processor: usize,
}

/// A concrete native observation source, not a mapping or ICR access permit.
/// Its constructor is supplied only by the actual native implementation.
#[derive(Clone, Copy)]
pub struct Probe {
    read: fn() -> Option<Observation>,
}

impl Probe {
    fn base_for(self, processor: usize) -> Option<Base> {
        let observed = (self.read)()?;
        if observed.processor != processor {
            return None;
        }
        Base::decode(observed.bits)
    }
}

/// Exclusive local xAPIC register owner, including ICR and EOI.
/// Drop neither retires a device mapping nor settles an uncertain send.
#[must_use]
pub struct LocalApic<'map> {
    base: Base,
    processor: usize,
    window: RegisterWindow<'map>,
    probe: Probe,
    icr: Icr,
    ipi_round: u64,
    reception: Reception,
    reception_round: u64,
    vectors: [u64; 4],
    timer: timer::Slot,
}

impl<'map> LocalApic<'map> {
    /// # Safety
    /// The actual caller has exclusive control of this processor's local APIC,
    /// including both ICR halves; the supplied page is the live UC mapping.
    /// Retain all original effects and mapping through every use or failure.
    /// No other entry may conflict with this controller during the sequence.
    /// Before readmitting a controller, settle all prior vector leases.
    pub unsafe fn admit(
        processor: usize,
        madt: Madt<'_>,
        mut window: RegisterWindow<'map>,
        probe: Probe,
    ) -> Result<Self, (RegisterWindow<'map>, Failure)> {
        let Some(base) = probe.base_for(processor) else {
            return Err((window, Failure::Scope));
        };
        if !base.matches(processor, madt)
            || window.physical() != base.physical
            || !window.is_aligned(Alignment::new(PAGE).expect("APIC page alignment"))
        {
            return Err((window, Failure::Scope));
        }
        // These are non-destructive read-only hardware observations.
        let id = unsafe { window.read_u32(ID) }.expect("APIC ID geometry");
        let version = unsafe { window.read_u32(VERSION) }.expect("APIC version geometry");
        if id >> DESTINATION_SHIFT != processor as u32 || !integrated(version) {
            return Err((window, Failure::Scope));
        }
        Ok(Self {
            base,
            processor,
            window,
            probe,
            icr: Icr::Idle,
            ipi_round: 0,
            reception: Reception::Idle,
            reception_round: 0,
            vectors: [0; 4],
            timer: timer::Slot::Unobserved,
        })
    }
}

mod reception;
pub use reception::{Claim, Reception, VectorLease};
mod timer;
pub use timer::{Countdown, Divider, TimerState};

#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
mod deadline;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub use deadline::DeadlineTimer;

#[cfg(any(test, all(limen_target, target_arch = "x86_64")))]
mod reminder;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub use reminder::CountdownTimer;

mod ipi;
pub use ipi::{IpiIssue, IpiRoute, IpiTarget};

#[cfg(all(limen_target, target_arch = "x86_64"))]
mod wake;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub use wake::{Idle, Wake, WakeReceiver};

#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(in crate::metal) mod native;

#[cfg(test)]
#[path = "../../../../../../tests/metal/interrupt/x86_64/internal/apic/mod.rs"]
mod tests;
