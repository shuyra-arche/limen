//! Bound integer calling convention. Only the installed native provider
//! interprets register numbers, instruction lengths or synchronous returns.

use super::transfer::Slot;
use core::ops::Range;

/// # Safety
/// The type must match the image's actual integer frame, including all
/// assembly offsets. The initial value and all captured frames are valid
/// for the lifetime of the caller's inline slot. No references may escape.
pub unsafe trait NativeUser: Copy {
    fn initial(entry: usize, stack: usize, arguments: [usize; 2]) -> Self;
    fn position(&self) -> (usize, usize);
    fn in_code(&self, code: Range<usize>) -> bool;
    fn call(&self, cause: usize, code: Range<usize>) -> Option<(u64, [u64; 6])>;
    fn reply(&mut self, words: [u64; 3]);
}

#[cfg_attr(
    not(any(limen_image = "elf", limen_image = "pecoff")),
    expect(
        dead_code,
        reason = "only an admitted native image can enter user code"
    )
)]
pub(crate) struct UserSet<F> {
    pub initial: fn(&mut F, usize, usize, [usize; 2]),
    pub position: fn(&F) -> (usize, usize),
    pub in_code: fn(&F, Range<usize>) -> bool,
    pub call: fn(&F, usize, Range<usize>) -> Option<(u64, [u64; 6])>,
    pub reply: fn(&mut F, [u64; 3]),
}

impl<B: Copy> UserSet<Slot<B>> {
    pub(super) const fn bind<N: NativeUser>() -> Self {
        const {
            assert!(size_of::<N>() == size_of::<B>());
            assert!(align_of::<N>() == align_of::<B>());
        }
        Self {
            initial: |slot, entry, stack, arguments| unsafe {
                core::ptr::from_mut(slot)
                    .cast::<N>()
                    .write(N::initial(entry, stack, arguments));
            },
            position: |slot| unsafe { (&*core::ptr::from_ref(slot).cast::<N>()).position() },
            in_code: |slot, code| unsafe {
                (&*core::ptr::from_ref(slot).cast::<N>()).in_code(code)
            },
            call: |slot, cause, code| unsafe {
                (&*core::ptr::from_ref(slot).cast::<N>()).call(cause, code)
            },
            reply: |slot, words| unsafe {
                (&mut *core::ptr::from_mut(slot).cast::<N>()).reply(words)
            },
        }
    }
}
