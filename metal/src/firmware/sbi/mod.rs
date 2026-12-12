/// Actual supervisor firmware entry selected by the trusted image.
///
/// # Safety
/// The implementation must invoke the current processor's SBI endpoint,
/// preserve the SBI register convention and return the original SBI result.
pub unsafe trait Transport {
    /// Order earlier ordinary memory accesses before any device I/O that a
    /// subsequent SBI software-interrupt call can use for delivery.
    fn order_ipi();

    /// # Safety
    /// The execution environment has SBI access and the inputs and retained
    /// effects meet the selected extension's contract.
    unsafe fn invoke(
        extension: usize,
        function: usize,
        first: usize,
        second: usize,
        third: usize,
    ) -> (isize, usize);
}

type Invoke = unsafe fn(usize, usize, usize, usize, usize) -> (isize, usize);

/// An immutable SBI entry supplied before the first native instruction.
#[derive(Clone, Copy)]
pub struct Call {
    invoke: Invoke,
    order_ipi: fn(),
}

impl Call {
    pub const fn new<T: Transport>() -> Self {
        Self {
            invoke: T::invoke,
            order_ipi: T::order_ipi,
        }
    }

    pub fn order_ipi(self) {
        (self.order_ipi)();
    }

    /// # Safety
    /// The call meets the conditions of the selected SBI extension.
    pub unsafe fn invoke(
        self,
        extension: usize,
        function: usize,
        first: usize,
        second: usize,
        third: usize,
    ) -> (isize, usize) {
        unsafe { (self.invoke)(extension, function, first, second, third) }
    }
}

#[cfg(any(test, limen_firmware = "sbi"))]
pub(in crate::firmware) mod probe;
#[cfg(limen_firmware = "sbi")]
pub(in crate::firmware) mod transport;

#[cfg(limen_firmware = "sbi")]
pub(crate) use transport::{extensions, reset, write_byte};
