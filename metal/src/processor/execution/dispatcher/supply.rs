//! Exclusive stacks and launch records supplied before binding.
use super::{DISPATCH_BYTES, DispatchSet, Dispatcher, ProcessorId};
use crate::processor::executor::local::stack::Stack;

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
    pub const fn resident(stacks: &'static mut [Stack<DISPATCH_BYTES>; CAPACITY]) -> Self {
        let mut set = Self::new();
        let mut i = 0;
        while i < CAPACITY {
            set.records[i].supplied_stack = Some(stacks[i].extent());
            i += 1;
        }
        set
    }

    /// Reserve the original Minor for its own non-returning dispatcher entry.
    /// No reference to the live stack's bytes is formed here.
    pub fn supply_minor(
        &mut self,
        index: usize,
        minor: &'static crate::processor::treaty::Minor,
    ) -> bool {
        let Some(record) = self.records.get_mut(index) else {
            return false;
        };
        if record.supplied_stack.is_some() || minor.stack_range().len() != DISPATCH_BYTES {
            return false;
        }
        record.supplied_stack = Some(minor.dispatch_extent());
        record.minor = Some(minor);
        true
    }

    /// Dedicate an independent, single-use terminal stack to this position.
    pub fn supply_panic(
        &mut self,
        index: usize,
        stack: &'static mut Stack<{ crate::processor::treaty::stack::PANIC }>,
    ) -> Result<(), &'static mut Stack<{ crate::processor::treaty::stack::PANIC }>> {
        let Some(record) = self.records.get_mut(index) else {
            return Err(stack);
        };
        if record.panic.is_some() {
            return Err(stack);
        }
        record.panic = Some(stack.extent());
        Ok(())
    }

    /// Slot zero is the major's own Minor. All other records belong to
    /// exact resident launch descriptors, independent of arrival order.
    pub fn prepare_runtime(&mut self, major: ProcessorId) -> bool {
        if CAPACITY == 0 || !self.runtime_ready() {
            return false;
        }
        self.records[0].major = Some(major);
        true
    }

    fn runtime_ready(&self) -> bool {
        self.complete()
            && self.records.iter().enumerate().all(|(index, record)| {
                record.minor.is_some() == (index != 0)
                    && record.panic.is_some()
                    && record.stack_range().len() == DISPATCH_BYTES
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
        if BYTES < DISPATCH_BYTES || record.supplied_stack.is_some() {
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
