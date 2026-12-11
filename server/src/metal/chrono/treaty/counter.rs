//! The native register source admitted by the original local clock.

pub(in crate::metal::chrono) use metal::chrono::Register;

/// Rejection of a native register source during clock admission.
#[cfg(limen_target)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BindError<Failure> {
    /// The verified local processor did not match.
    Context,
    /// The original provider rejected the source description.
    Source(Failure),
}
