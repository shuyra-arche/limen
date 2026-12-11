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

    /// Retain this exact protection state while hiding its native mask type.
    pub const fn source(&self) -> ProtectionSource<'_> {
        ProtectionSource(self)
    }

    /// # Safety
    /// The caller has just verified this processor's ordinary entry and this
    /// is its original protection state. All releases stay on that processor.
    pub unsafe fn acquire(&self) -> Protection<'_> {
        unsafe { self.source().acquire() }
    }
}

trait State {
    fn depth(&self) -> Option<usize>;
    unsafe fn enter(&self);
    fn leave(&self);
}

impl<M: Masking> State for LocalProtection<M> {
    fn depth(&self) -> Option<usize> {
        self.depth()
    }

    unsafe fn enter(&self) {
        let saved = unsafe { M::mask() };
        let active = match self.active.get() {
            Some(outer) => Active {
                depth: outer.depth.checked_add(1).expect("local protection depth"),
                ..outer
            },
            None => Active { saved, depth: 1 },
        };
        self.active.set(Some(active));
    }

    fn leave(&self) {
        let active = self.active.get().expect("active local protection");
        if active.depth == 1 {
            // Publish the idle state before a restored interrupt can enter.
            self.active.set(None);
            unsafe { M::restore(active.saved) };
        } else {
            self.active.set(Some(Active {
                depth: active.depth - 1,
                ..active
            }));
        }
    }
}

impl<M: Masking> Default for LocalProtection<M> {
    fn default() -> Self {
        Self::new()
    }
}

/// Access to the original protection state for one processor.
#[derive(Clone, Copy)]
pub struct ProtectionSource<'a>(&'a dyn State);

impl<'a> ProtectionSource<'a> {
    pub fn depth(self) -> Option<usize> {
        self.0.depth()
    }

    /// # Safety
    /// The caller has just verified this processor's ordinary entry and this
    /// is its original protection state. All releases stay on that processor.
    pub unsafe fn acquire(self) -> Protection<'a> {
        unsafe { self.0.enter() };
        Protection {
            source: self,
            processor_local: PhantomData,
        }
    }
}

/// An ordinary local protection window. The last guard restores the first mask.
#[must_use]
pub struct Protection<'a> {
    source: ProtectionSource<'a>,
    processor_local: PhantomData<*mut ()>,
}

impl Protection<'_> {
    pub fn is_outer(&self) -> bool {
        self.source.depth() == Some(1)
    }
}

impl Drop for Protection<'_> {
    fn drop(&mut self) {
        self.source.0.leave();
    }
}
