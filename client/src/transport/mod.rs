//! A synchronous call borrows its input and output through the return.

use limen_treaty::routing::{Kind, Selector};

#[cfg(all(
    any(target_os = "none", target_os = "uefi"),
    target_endian = "little",
    any(
        target_arch = "riscv64",
        target_arch = "aarch64",
        target_arch = "x86_64"
    )
))]
pub mod native;

/// Implementations must return the original three words without retrying.
pub trait Transport {
    fn invoke(&mut self, frame: Frame<'_>) -> [u64; 3];
}

impl<T: Transport + ?Sized> Transport for &mut T {
    fn invoke(&mut self, frame: Frame<'_>) -> [u64; 3] {
        (**self).invoke(frame)
    }
}

/// Only the client constructs frames. The addresses are valid for this call
/// and must never be retained across a return or used for a later Recall.
pub struct Frame<'a> {
    selector: Selector,
    words: [u64; 6],
    input: &'a [u64],
    output: &'a mut [u64],
}

impl<'a> Frame<'a> {
    pub(crate) fn register(kind: Kind, words: [u64; 6]) -> Self {
        Self {
            selector: Selector::register(kind),
            words,
            input: &[],
            output: &mut [],
        }
    }

    pub(crate) fn inspect(
        route: u64,
        sequence: u64,
        input: &'a [u64; 2],
        output: &'a mut [u64; 5],
    ) -> Self {
        Self {
            selector: Selector::BUFFER_REQUEST,
            words: [route, sequence, 0, 0, 0, 0],
            input,
            output,
        }
    }

    pub(crate) fn recall(receipt: u64, sequence: u64, output: &'a mut [u64; 5]) -> Self {
        Self {
            selector: Selector::BUFFER_RECALL,
            words: [receipt, sequence, 0, 0, 0, 0],
            input: &[],
            output,
        }
    }

    pub fn selector(&self) -> Selector {
        self.selector
    }

    pub fn input(&self) -> &[u64] {
        self.input
    }

    pub fn output(&mut self) -> &mut [u64] {
        self.output
    }

    pub fn words(&mut self) -> [u64; 6] {
        let mut words = self.words;
        if !self.input.is_empty() {
            words[2] = self.input.as_ptr() as u64;
            words[3] = core::mem::size_of_val(self.input) as u64;
        }
        if !self.output.is_empty() {
            let at = if self.selector.kind() == Kind::Request {
                4
            } else {
                3
            };
            words[at] = self.output.as_mut_ptr() as u64;
            words[at + 1] = core::mem::size_of_val(self.output) as u64;
        }
        words
    }
}
