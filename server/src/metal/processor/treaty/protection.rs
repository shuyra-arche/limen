//! Internal contract for the original native interrupt mask.

/// The selected backend owns the machine representation and instructions.
///
/// # Safety
/// An implementation must mask the ordinary local interrupts covered by its
/// admitted execution profile and return their original mask. Restoration
/// must restore that original state, not unconditionally enable interrupts.
/// It must preserve the ordering of ordinary protected operations with
/// respect to interrupt delivery. Neither operation grants a reception line
/// or excludes non-maskable exceptions.
pub(in crate::metal::processor) unsafe trait Masking {
    /// Copying this representation inside the common protection state does
    /// not grant another opportunity to restore the hardware mask.
    type Mask: Copy;

    /// # Safety
    /// The caller has verified the current ordinary local entry. The actual
    /// processor and its original mask remain bound to the protection window.
    unsafe fn mask() -> Self::Mask;

    /// # Safety
    /// The mask belongs to the original outer window of this processor.
    /// All nested protection and ordinary protected operations have settled;
    /// the caller consumes the original restoration responsibility once.
    unsafe fn restore(mask: Self::Mask);
}
