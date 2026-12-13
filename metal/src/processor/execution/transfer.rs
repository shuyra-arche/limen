//! Link one provider's real save pair to an image's inline storage.
//! The storage carries no target register names or callable authority.

use core::{mem::MaybeUninit, ops::Range};
type Entry = extern "C" fn(*const ()) -> !;

/// Ordinary ABI continuation operations for the actual linked save shape.
///
/// # Safety
/// The implementation preserves every state component required by the
/// admitted call ABI and execution profile, including the real stack and
/// resume position. Processor-local controls are not owned by this storage.
/// The selected native ABI and its initial entry must agree. A zeroed outgoing
/// area is unprepared and grants no entry. Switching initializes every
/// byte required by the subsequent projection. Storage has no destructor.
pub unsafe trait NativeSwitch: Sized {
    /// These are profile capabilities, never a grant for a particular Unit.
    const PAIRED_CONTEXT: bool;
    const FUNDED_PEER: bool;

    fn initial(stack: usize, entry: extern "C" fn(*const ()) -> !) -> Self;

    /// # Safety
    /// The caller owns the live outgoing save area and the admitted incoming
    /// continuation. Both stacks, save areas, code and arguments remain live
    /// across the transfer. The original local switching conditions hold.
    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ());

    /// # Safety
    /// The original caller has settled every abandoned obligation and owns
    /// the new, aligned, resident stack and entry under the admitted ABI.
    unsafe fn start_stack(
        stack: usize,
        entry: extern "C" fn(*const ()) -> !,
        argument: *const (),
    ) -> !;
}

/// Complete asynchronous frame in the admitted native profile. Its ordinary
/// counterpart must be the exact save shape that this frame can restore.
///
/// # Safety
/// The implementation interprets the actual capture and return ABI. It
/// preserves all state that can be live at the interrupted instruction;
/// the ordinary call-preserved subset alone does not qualify a frame.
/// Every callback must provide a fully valid Self of the exact bound type.
/// Uninitialized lanes must use MaybeUninit. The object and its copies
/// remain valid through the original owner’s retention and retirement.
pub unsafe trait NativeFrame: Copy {
    type Saved: NativeSwitch;

    /// Synchronous capture and retained fault recovery are both available.
    const PAGE_FAULT: bool;

    /// Check the privilege and control state at the original native entry.
    fn admitted(&self) -> bool;
    fn instruction(&self) -> usize;

    /// Check the saved instruction and native frame shape, not the caller's
    /// authority to stop or resume an occupancy.
    fn valid_for(&self, span: &Range<usize>) -> bool;

    /// Project the already suspended dispatcher's ordinary ABI continuation.
    /// The original capture must first be retained or legally abandoned.
    /// This only edits the frame; it does not prove actual departure.
    ///
    /// # Safety
    /// The caller owns the admitted native return and exact saved dispatcher.
    unsafe fn return_to(&mut self, saved: &Self::Saved);

    /// Save the new dispatcher and restore the complete original frame.
    ///
    /// # Safety
    /// The caller owns the inactive frame on its original processor under
    /// a valid return relation and covered entry. Its stack and all native
    /// dependencies remain live; the outgoing save area is exclusive.
    unsafe fn resume(&self, outgoing: *mut Self::Saved);
}

/// A fixed image layout with no validity assumptions about padding,
/// inactive vector lanes, or the contents of an unprepared save area.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Slot<B: Copy>(MaybeUninit<B>);

impl<B: Copy> Slot<B> {
    pub(crate) const EMPTY: Self = Self(MaybeUninit::zeroed());
}

#[cfg_attr(
    not(any(limen_image = "elf", limen_image = "pecoff")),
    expect(dead_code, reason = "host cannot enter a resident execution")
)]
pub(crate) struct Transfer<S, F> {
    pub page_fault: bool,
    pub paired_context: bool,
    pub funded_peer: bool,
    pub initial: fn(usize, Entry) -> S,
    pub switch: unsafe fn(*mut S, *const S, *const ()),
    pub start_stack: unsafe fn(usize, Entry, *const ()) -> !,
    pub instruction: fn(&F) -> Option<usize>,
    pub valid_for: fn(&F, &Range<usize>) -> bool,
    pub project: unsafe fn(&mut F, &S),
    pub resume: unsafe fn(&F, *mut S),
}

impl<S: Copy, F: Copy> Transfer<Slot<S>, Slot<F>> {
    /// All conversions stay inside this one monomorphization. Only the
    /// original backend may supply the live frame to the image callback.
    /// All later frame copies are of that exact captured representation.
    pub(super) const fn bind<N: NativeFrame>() -> Self {
        const {
            assert!(size_of::<S>() == size_of::<N::Saved>());
            assert!(align_of::<S>() == align_of::<N::Saved>());
            assert!(!core::mem::needs_drop::<N::Saved>());
            assert!(size_of::<F>() == size_of::<N>());
            assert!(align_of::<F>() == align_of::<N>());
        }
        Self {
            page_fault: N::PAGE_FAULT,
            paired_context: N::Saved::PAIRED_CONTEXT,
            funded_peer: N::Saved::FUNDED_PEER,
            initial: |stack, entry| {
                let mut slot = Slot::<S>::EMPTY;
                unsafe {
                    slot.0
                        .as_mut_ptr()
                        .cast::<N::Saved>()
                        .write(N::Saved::initial(stack, entry))
                };
                slot
            },
            switch: |out, input, arg| unsafe { N::Saved::switch(out.cast(), input.cast(), arg) },
            start_stack: N::Saved::start_stack,
            instruction: |f| {
                let native = unsafe { &*f.0.as_ptr().cast::<N>() };
                native.admitted().then(|| native.instruction())
            },
            valid_for: |f, span| unsafe { (&*f.0.as_ptr().cast::<N>()).valid_for(span) },
            project: |f, s| unsafe {
                (&mut *f.0.as_mut_ptr().cast::<N>()).return_to(&*s.0.as_ptr().cast())
            },
            resume: |f, out| unsafe { (&*f.0.as_ptr().cast::<N>()).resume(out.cast()) },
        }
    }
}

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(super) use super::backend::{Frame, Saved};
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(crate) fn current() -> &'static Transfer<Saved, Frame> {
    &super::backend::execution().transfer
}

#[cfg(test)]
#[path = "../../../tests/processor/execution/transfer.rs"]
mod tests;
