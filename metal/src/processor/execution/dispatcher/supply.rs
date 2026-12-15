//! Exclusive stacks and launch records supplied before binding.
use super::{DispatchSet, Dispatcher, ProcessorId};
use crate::processor::{
    executor::local::stack::Stack,
    treaty::{LaunchRecord, stack},
};
use core::sync::atomic::Ordering::Relaxed;

/// Eligibility for the first stack handoff. Ordinary execution uses the
/// bound local slot and its stack extent independently of this selection.
pub(super) enum Entry {
    Independent,
    Boot(ProcessorId),
    Peer(&'static LaunchRecord),
}

impl<Occupancy: 'static> DispatchSet<Occupancy> {
    /// Complete sets have disjoint stack ranges, so at most one original
    /// launch can qualify this processor and stack pointer.
    pub(super) fn running_peer(
        &self,
        processor: ProcessorId,
        sp: usize,
    ) -> Option<(usize, &'static LaunchRecord)> {
        self.records.iter().enumerate().find_map(|(slot, record)| {
            let Entry::Peer(launch) = record.entry else {
                return None;
            };
            launch
                .running_on(processor.get(), sp)
                .then_some((slot, launch))
        })
    }

    pub(super) fn reserve(&self, processor: ProcessorId, sp: usize) -> Option<usize> {
        let claim = |record: &Dispatcher<Occupancy>| {
            record
                .reserved
                .compare_exchange(false, true, Relaxed, Relaxed)
                .is_ok()
        };
        // A peer already on its launch stack must claim that exact slot.
        // Contention cannot redirect it to independent storage.
        if let Some((slot, _)) = self.running_peer(processor, sp) {
            return claim(&self.records[slot]).then_some(slot);
        }
        self.records.iter().position(|record| match record.entry {
            Entry::Independent => claim(record),
            Entry::Boot(id) if id == processor => claim(record),
            _ => false,
        })
    }
}

/// Resident storage for the machine records, supplied by the trusted image.
pub struct Dispatchers<Occupancy, const CAPACITY: usize> {
    records: [Dispatcher<Occupancy>; CAPACITY],
}

impl<Occupancy, const CAPACITY: usize> Dispatchers<Occupancy, CAPACITY> {
    pub const fn new() -> Self {
        Self {
            records: [const { Dispatcher::new() }; CAPACITY],
        }
    }

    /// Construct a fully funded resident set from exclusive image materials.
    pub const fn resident(stacks: &'static mut [Stack<{ stack::DISPATCHER }>; CAPACITY]) -> Self {
        let mut set = Self::new();
        let mut i = 0;
        while i < CAPACITY {
            set.records[i].supplied_stack = Some(stacks[i].extent());
            i += 1;
        }
        set
    }

    /// Use the launch record and its existing stack for dispatcher entry.
    /// No reference to the live stack's bytes is formed here.
    pub fn supply_minor(&mut self, index: usize, launch: &'static LaunchRecord) -> bool {
        let Some(record) = self.records.get_mut(index) else {
            return false;
        };
        if record.supplied_stack.is_some() || launch.stack_range().len() != stack::DISPATCHER {
            return false;
        }
        record.supplied_stack = Some(launch.dispatch_extent());
        record.entry = Entry::Peer(launch);
        true
    }

    /// Dedicate an independent, single-use terminal stack to this position.
    pub fn supply_panic(
        &mut self,
        index: usize,
        stack: &'static mut Stack<{ stack::PANIC }>,
    ) -> Result<(), &'static mut Stack<{ stack::PANIC }>> {
        let Some(record) = self.records.get_mut(index) else {
            return Err(stack);
        };
        if record.panic.is_some() {
            return Err(stack);
        }
        record.panic = Some(stack.extent());
        Ok(())
    }

    /// Slot zero binds the boot processor to its own dispatcher stack without
    /// a launch record. Each peer keeps its original record and stack.
    pub fn prepare_runtime(&mut self, major: ProcessorId) -> bool {
        if CAPACITY == 0 || !self.runtime_ready() {
            return false;
        }
        self.records[0].entry = Entry::Boot(major);
        true
    }

    fn runtime_ready(&self) -> bool {
        self.complete()
            && self.records.iter().enumerate().all(|(index, record)| {
                matches!(record.entry, Entry::Peer(_)) == (index != 0)
                    && record.panic.is_some()
                    && record.stack_range().len() == stack::DISPATCHER
            })
    }

    pub fn complete(&self) -> bool {
        self.records.iter().enumerate().all(|(i, record)| {
            let Some(stack) = &record.supplied_stack else {
                return false;
            };
            let range = stack.range();
            self.records[..i].iter().all(|prior| {
                let other = prior.stack_range();
                range.end <= other.start || other.end <= range.start
            })
        })
    }

    /// Supply a resident dispatcher stack before binding this set.
    /// Rejection returns the original exclusive platform storage.
    pub fn supply<const BYTES: usize>(
        &mut self,
        index: usize,
        storage: &'static mut Stack<BYTES>,
    ) -> Result<(), &'static mut Stack<BYTES>> {
        let Some(record) = self.records.get_mut(index) else {
            return Err(storage);
        };
        if BYTES < stack::DISPATCHER || record.supplied_stack.is_some() {
            return Err(storage);
        }
        record.supplied_stack = Some(storage.extent());
        Ok(())
    }

    pub fn bind(&'static mut self) -> DispatchSet<Occupancy> {
        assert!(self.complete(), "incomplete dispatcher supply");
        DispatchSet {
            records: &self.records,
        }
    }
}

impl<Occupancy, const CAPACITY: usize> Default for Dispatchers<Occupancy, CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}
