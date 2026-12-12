//! Original dispatcher identity and its evidence of actual departure.

use crate::processor::treaty::{
    Continuation, DispatchError, Dispatcher, LocalExecution, ProcessorId, cooperative_ready,
};

/// The original machine records, bound once from resident storage.
pub struct DispatchSet<Occupancy: 'static> {
    pub(crate) records: &'static [Dispatcher<Occupancy>],
}

impl<Occupancy: 'static> DispatchSet<Occupancy> {
    pub fn records(&self) -> &'static [Dispatcher<Occupancy>] {
        self.records
    }

    pub fn identity(&self) -> DispatchIdentity {
        DispatchIdentity::of(self.records)
    }
}

impl<Occupancy: Copy + Eq + 'static> DispatchSet<Occupancy> {
    pub fn current_dispatcher(
        &self,
    ) -> Result<(ProcessorId, LocalExecution<'static, Occupancy>), DispatchError> {
        let dispatcher = self.resident_dispatcher()?;
        if !cooperative_ready() {
            return Err(DispatchError::Unsupported);
        }
        Ok(dispatcher)
    }

    pub fn current_processor(&self) -> Result<ProcessorId, DispatchError> {
        self.current_dispatcher().map(|(processor, _)| processor)
    }

    /// Read the original synchronous failure only after actual machine departure.
    pub fn pending_page_fault(
        &self,
        occupancy: Occupancy,
    ) -> Result<Option<crate::processor::treaty::PageFaultReport>, DispatchError> {
        let (_, local) = self.resident_dispatcher()?;
        Ok(local
            .stopped()
            .filter(|r| r.occupancy() == occupancy)
            .and_then(|r| r.page_fault()))
    }

    /// Identity read on the original resident dispatcher stack.
    pub fn resident_processor(&self) -> Result<ProcessorId, DispatchError> {
        self.resident_dispatcher().map(|(processor, _)| processor)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct DispatchIdentity(usize);

impl DispatchIdentity {
    pub fn of<Occupancy>(records: &[Dispatcher<Occupancy>]) -> Self {
        Self(records.as_ptr().addr())
    }
}

#[derive(Clone, Copy)]
pub struct LeaveReceipt<Occupancy> {
    pub(super) occupancy: Occupancy,
    pub(super) departure: Departure,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Departure {
    PageFault(crate::processor::treaty::PageFaultReport),
    Cooperative,
    PreparationDenied,
    Discarded,
    Suspended,
    Unused,
}

impl<Occupancy> LeaveReceipt<Occupancy> {
    pub fn occupancy(self) -> Occupancy {
        self.occupancy
    }

    pub fn discarded(self) -> bool {
        self.departure == Departure::Discarded
    }

    pub fn cooperative(self) -> bool {
        self.departure == Departure::Cooperative
    }

    pub fn page_fault(self) -> Option<crate::processor::treaty::PageFaultReport> {
        match self.departure {
            Departure::PageFault(report) => Some(report),
            _ => None,
        }
    }

    pub fn suspended(self) -> bool {
        self.departure == Departure::Suspended
    }

    pub fn preparation_denied(self) -> bool {
        self.departure == Departure::PreparationDenied
    }

    pub fn unused(self) -> bool {
        self.departure == Departure::Unused
    }
}

/// Which timer request may select a full-frame return for this occupancy.
#[derive(Clone, Copy)]
pub enum TimerRecovery {
    Targeted(&'static Continuation),
    SchedulingTick(&'static Continuation),
}

/// The trusted runtime entry and its input in permanent storage.
pub struct RuntimeEntry<T: 'static> {
    entry: fn(&'static T) -> !,
    input: T,
}

impl<T: 'static> RuntimeEntry<T> {
    pub const fn new(entry: fn(&'static T) -> !, input: T) -> Self {
        Self { entry, input }
    }

    pub fn input(&self) -> &T {
        &self.input
    }

    pub(super) extern "C" fn enter(argument: *const ()) -> ! {
        // The only caller transfers a static reference to this original entry.
        let runtime = unsafe { &*argument.cast::<Self>() };
        (runtime.entry)(&runtime.input)
    }
}
