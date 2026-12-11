use core::{cell::Cell, marker::PhantomData};

/// Pairs native masking and restoration on one admitted processor.
///
/// # Safety
/// Masking must prevent the local interrupts covered by the admitted profile
/// and preserve their original mask. Both operations must order ordinary
/// protected work with respect to IRQ delivery. They grant neither reception
/// rights nor exclusion of non-maskable exceptions.
pub unsafe trait Masking {
    type Mask: Copy;

    /// # Safety
    /// The caller has verified the current ordinary processor entry.
    unsafe fn mask() -> Self::Mask;

    /// # Safety
    /// The mask is from the original outer window on this processor. Nested
    /// protection and the ordinary protected obligations have settled.
    unsafe fn restore(mask: Self::Mask);
}

#[derive(Clone, Copy)]
struct Active<M> {
    saved: M,
    depth: usize,
}

/// The machine protection state of one installed processor.
pub struct LocalProtection<M: Masking> {
    active: Cell<Option<Active<M::Mask>>>,
}

impl<M: Masking> LocalProtection<M> {
    pub const fn new() -> Self {
        Self {
            active: Cell::new(None),
        }
    }

    pub fn depth(&self) -> Option<usize> {
        self.active.get().map(|active| active.depth)
    }

    /// # Safety
    /// The caller has just verified this processor's ordinary entry and this
    /// is its original protection state. All releases stay on that processor.
    pub unsafe fn acquire(&self) -> Protection<'_, M> {
        let saved = unsafe { M::mask() };
        let active = match self.active.get() {
            Some(outer) => Active {
                depth: outer.depth.checked_add(1).expect("local protection depth"),
                ..outer
            },
            None => Active { saved, depth: 1 },
        };
        self.active.set(Some(active));
        Protection {
            state: self,
            processor_local: PhantomData,
        }
    }
}

impl<M: Masking> Default for LocalProtection<M> {
    fn default() -> Self {
        Self::new()
    }
}

/// An ordinary local protection window. The last guard restores the first mask.
#[must_use]
pub struct Protection<'a, M: Masking> {
    state: &'a LocalProtection<M>,
    processor_local: PhantomData<*mut ()>,
}

impl<M: Masking> Protection<'_, M> {
    pub fn is_outer(&self) -> bool {
        self.state.depth() == Some(1)
    }
}

impl<M: Masking> Drop for Protection<'_, M> {
    fn drop(&mut self) {
        let active = self.state.active.get().expect("active local protection");
        if active.depth == 1 {
            // Publish the idle state before a restored interrupt can enter.
            self.state.active.set(None);
            unsafe { M::restore(active.saved) };
        } else {
            self.state.active.set(Some(Active {
                depth: active.depth - 1,
                ..active
            }));
        }
    }
}
