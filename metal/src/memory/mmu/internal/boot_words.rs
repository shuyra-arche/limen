//! Exactly two fixed initial User buffer positions of one retained root.
use super::{Native, Usage, user_buffer::UserBuffer};
use crate::memory::mmu::{
    table::TableError,
    treaty::{Context, TableMaterial},
};
use crate::model::{InternalAddress, PhysicalAddress, PhysicalRange};

/// One appointed startup aperture. Its addresses are not independent
/// permissions and it is never issued from a raw native root observation.
pub struct BootWords {
    root: PhysicalAddress,
    input: usize,
    input_words: usize,
    output: usize,
    output_words: usize,
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    /// # Safety
    /// Retain the exact noneditable initial mappings and ordinary RAM until
    /// the original Source, its Users, and native effects are retired.
    pub unsafe fn boot_words(
        &mut self,
        input: (InternalAddress, PhysicalRange),
        output: (InternalAddress, PhysicalRange),
        mode: M::Mode,
    ) -> Result<BootWords, TableError<M::Error>> {
        unsafe { self.boot_input::<2>(input, output, mode) }
    }

    /// Admit either the original pair or an explicitly funded six-word input.
    /// # Safety
    /// Retain all N words under the same conditions as [Self::boot_words].
    pub unsafe fn boot_input<const N: usize>(
        &mut self,
        input: (InternalAddress, PhysicalRange),
        output: (InternalAddress, PhysicalRange),
        mode: M::Mode,
    ) -> Result<BootWords, TableError<M::Error>> {
        if !matches!(N, 2 | 6) {
            return Err(TableError::Scope);
        }
        unsafe { self.boot_buffers::<N, 5>(input, output, mode) }
    }

    /// Appoint two disjoint positions bounded by their exact page and word count.
    ///
    /// # Safety
    /// Retain both full extents under the conditions of [Self::boot_words].
    pub unsafe fn boot_buffers<const N: usize, const O: usize>(
        &mut self,
        input: (InternalAddress, PhysicalRange),
        output: (InternalAddress, PhysicalRange),
        mode: M::Mode,
    ) -> Result<BootWords, TableError<M::Error>> {
        const WORDS: usize = super::PAGE_BYTES as usize / size_of::<u64>();
        if N == 0
            || O == 0
            || N > WORDS
            || O > WORDS
            || !Native::SUPPORTED
            || input.1.overlaps(output.1)
        {
            return Err(TableError::Scope);
        }
        let root = self
            .installed()
            .and_then(|(_, ctx)| ctx.root())
            .ok_or(TableError::State)?;
        let input = Native::appoint::<N, M>(self, input, false, mode)?;
        let output = Native::appoint::<O, M>(self, output, true, mode)?;
        let input_end = input
            .checked_add(N * size_of::<u64>())
            .ok_or(TableError::Scope)?;
        let output_end = output
            .checked_add(O * size_of::<u64>())
            .ok_or(TableError::Scope)?;
        if input < output_end && output < input_end {
            return Err(TableError::Scope);
        }
        Ok(BootWords {
            root,
            input,
            input_words: N,
            output,
            output_words: O,
        })
    }
}

impl BootWords {
    pub fn accepts_input(&self, context: Context, address: u64) -> bool {
        Some(self.root) == context.root() && self.input as u64 == address
    }
    pub fn accepts_output(&self, context: Context, address: u64) -> bool {
        Some(self.root) == context.root() && self.output as u64 == address
    }

    pub fn output_bytes(&self) -> u64 {
        (self.output_words * size_of::<u64>()) as u64
    }

    /// # Safety
    /// Retain the real original Source and checked local execution after
    /// the Turn. No suspension can intervene before the copy.
    pub unsafe fn read(&self, context: Context) -> Option<[u64; 2]> {
        unsafe { self.read_input(context) }
    }

    /// # Safety
    /// Same as [Self::read]. The appointed range must include every word.
    pub unsafe fn read_input<const N: usize>(&self, context: Context) -> Option<[u64; N]> {
        let mut words = [0; N];
        unsafe { self.read_slice(context, &mut words) }.then_some(words)
    }

    /// # Safety
    /// As for [Self::read_input]. All reads stay within the original input.
    pub unsafe fn read_slice(&self, context: Context, words: &mut [u64]) -> bool {
        if words.is_empty() || words.len() > self.input_words {
            return false;
        }
        if Some(self.root) != context.root() || !context.is_current() {
            return false;
        }
        unsafe { Native::read_initial(self.input, words) }
    }

    /// # Safety
    /// Same as read, for this exact originally appointed writable position.
    pub unsafe fn write<const N: usize>(&self, context: Context, words: [u64; N]) -> bool {
        unsafe { self.write_slice(context, &words) }
    }

    /// # Safety
    /// The same live output appointment as [Self::write] covers the entire slice.
    pub unsafe fn write_slice(&self, context: Context, words: &[u64]) -> bool {
        if words.is_empty() || words.len() > self.output_words {
            return false;
        }
        if Some(self.root) != context.root() || !context.is_current() {
            return false;
        }
        unsafe { Native::write_initial(self.output, words) }
    }
}
