//! Actual x86_64 descriptor layouts and their pure encodings.

pub(crate) use crate::processor::entry::x86_64::{
    Descriptor, Gate, IDT_ENTRIES, TaskState, long_kernel_code, task_descriptor,
};

#[cfg(test)]
#[path = "../../../../tests/processor/description/x86_64/descriptor.rs"]
mod tests;
