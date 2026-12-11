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

/// Provides the idle instruction for this masking and entry profile.
///
/// # Safety
/// Waiting must preserve the profile's ordinary entry and return with its
/// local interrupt dispatch masked. Any interrupt delivered during the wait
/// must enter through the admitted runtime entry.
pub unsafe trait Idle: Masking {
    /// # Safety
    /// The current ordinary entry is admitted, dispatch is masked, and at
    /// least one admitted wake source stays enabled. No local protection or
    /// ordinary borrow reachable by the interrupt may be held.
    unsafe fn wait_for_interrupt();
}

#[derive(Clone, Copy)]
struct Active<M> {
    saved: M,
    depth: usize,
}

/// The machine protection state of one installed processor.
pub struct LocalProtection<M: Masking> {
    active: Cell<Option<Active<M::Mask>>>,
    idle: Option<unsafe fn()>,
}

impl<M: Masking> LocalProtection<M> {
    pub const fn new() -> Self {
        Self {
            active: Cell::new(None),
            idle: None,
        }
    }

    /// Select the matching native wait instruction with this protection state.
    pub const fn with_idle() -> Self
    where
        M: Idle,
    {
        Self {
            idle: Some(M::wait_for_interrupt),
            ..Self::new()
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
    fn idle(&self) -> Option<unsafe fn()>;
    unsafe fn enter(&self);
    fn leave(&self);
}

impl<M: Masking> State for LocalProtection<M> {
    fn depth(&self) -> Option<usize> {
        self.depth()
    }

    fn idle(&self) -> Option<unsafe fn()> {
        self.idle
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

    /// Wait once if this profile supplies an idle instruction and no local
    /// protection is active. The caller must recheck the original wake source.
    ///
    /// # Safety
    /// This state belongs to the current ordinary entry. Dispatch is masked,
    /// an admitted wake source stays enabled, and the caller holds no borrow
    /// reachable by an interrupt.
    pub unsafe fn wait_for_interrupt(self) -> bool {
        let Some(wait) = self.0.idle() else {
            return false;
        };
        if self.depth().is_some() {
            return false;
        }
        unsafe { wait() };
        true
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
