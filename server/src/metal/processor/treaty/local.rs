//! Internal contract for the original resident local storage and its registers.

/// Locates the permanent native storage of the current processor.
///
/// # Safety
/// The returned address must be zero or the exposed address of the exact
/// live Storage supplied for this processor, with the original provenance.
/// No other processor's storage or arbitrary inherited address may be
/// returned. A migrated continuation must observe its current location.
pub(in crate::metal::processor) unsafe trait LocalAddress {
    type Storage: 'static;

    fn address() -> usize;
}

/// The native machine operations used by trusted startup.
///
/// # Safety
/// Installation must address the original resident storage on the executing
/// processor. Stack observation must read its actual active stack pointer.
/// Both operations obey the admitted execution profile.
#[cfg(limen_target)]
pub(in crate::metal::processor) unsafe trait LocalRegisters:
    LocalAddress
{
    /// # Safety
    /// Only trusted entry may install the fresh, exclusive permanent storage,
    /// before ordinary access, interrupts or continuation transfer.
    unsafe fn install(storage: &'static Self::Storage);

    fn stack_pointer() -> usize;
}
