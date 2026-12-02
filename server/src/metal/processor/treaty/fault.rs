//! Logical reason for a captured translation fault.

/// The attempted access reported by the original native capture.
/// Hardware cause registers and wire encodings belong to their own adapters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageFaultCause {
    Instruction,
    Load,
    Store,
}
