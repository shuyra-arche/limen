/// Actual supervisor firmware entry selected by the trusted image.
///
/// # Safety
/// The implementation must invoke the current processor's SBI endpoint,
/// preserve the SBI register convention and return the original SBI result.
pub unsafe trait Transport {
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
pub struct Call(Invoke);

impl Call {
    pub const fn new<T: Transport>() -> Self {
        Self(T::invoke)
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
        unsafe { (self.0)(extension, function, first, second, third) }
    }
}
