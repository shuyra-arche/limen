//! Ordered access to a local timer comparator.

#[derive(Clone, Copy)]
pub struct TimerControl {
    pub enabled: bool,
    pub masked: bool,
    pub asserted: bool,
}

/// The original local comparator selected with its clock domain and input.
///
/// # Safety
/// Every operation must observe or access the comparator of the current
/// processor. Enable and mask must include the machine's completion ordering.
pub unsafe trait Comparator {
    /// # Safety
    /// The current processor has access to the selected comparator.
    unsafe fn control() -> TimerControl;

    /// # Safety
    /// The current processor has access to the selected comparator.
    unsafe fn compare() -> u64;

    /// # Safety
    /// The caller owns the comparator and retains its interrupt obligation.
    unsafe fn arm(target: u64);

    /// # Safety
    /// The caller owns the comparator and can reconcile its pending input.
    unsafe fn mask();
}

/// Immutable operations for the selected native comparator.
pub struct ComparatorOperations {
    pub control: unsafe fn() -> TimerControl,
    pub compare: unsafe fn() -> u64,
    pub arm: unsafe fn(u64),
    pub mask: unsafe fn(),
}

impl ComparatorOperations {
    pub const fn new<C: Comparator>() -> Self {
        Self {
            control: C::control,
            compare: C::compare,
            arm: C::arm,
            mask: C::mask,
        }
    }
}

/// Select the virtual comparator paired with the Platform's counter and PPI.
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_virtual_comparator {
    ($comparator:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_VIRTUAL_COMPARATOR: $crate::interrupt::timer::ComparatorOperations =
            $crate::interrupt::timer::ComparatorOperations::new::<$comparator>();
    };
}
