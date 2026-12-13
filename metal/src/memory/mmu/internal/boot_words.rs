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
        if !Native::SUPPORTED || input.1.overlaps(output.1) {
            return Err(TableError::Scope);
        }
        let root = self
            .installed()
            .and_then(|(_, ctx)| ctx.root())
            .ok_or(TableError::State)?;
        let input = Native::appoint::<N, M>(self, input, false, mode)?;
        let output = Native::appoint::<5, M>(self, output, true, mode)?;
        let input_end = input
            .checked_add(N * size_of::<u64>())
            .ok_or(TableError::Scope)?;
        let output_end = output
            .checked_add(5 * size_of::<u64>())
            .ok_or(TableError::Scope)?;
        if input < output_end && output < input_end {
            return Err(TableError::Scope);
        }
        Ok(BootWords {
            root,
            input,
            input_words: N,
            output,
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

    /// # Safety
    /// Retain the real original Source and checked local execution after
    /// the Turn. No suspension can intervene before the copy.
    pub unsafe fn read(&self, context: Context) -> Option<[u64; 2]> {
        unsafe { self.read_input(context) }
    }

    /// # Safety
    /// Same as [Self::read]. The appointed range must include every word.
    pub unsafe fn read_input<const N: usize>(&self, context: Context) -> Option<[u64; N]> {
        if N == 0 || N > self.input_words {
            return None;
        }
        if Some(self.root) != context.root() || !context.is_current() {
            return None;
        }
        unsafe { Native::read_initial(self.input) }
    }

    /// # Safety
    /// Same as read, for this exact originally appointed writable position.
    pub unsafe fn write<const N: usize>(&self, context: Context, words: [u64; N]) -> bool {
        unsafe { self.write_slice(context, &words) }
    }

    /// # Safety
    /// The same live output appointment as [Self::write] covers the entire slice.
    pub unsafe fn write_slice(&self, context: Context, words: &[u64]) -> bool {
        if words.is_empty() || words.len() > 5 {
            return false;
        }
        if Some(self.root) != context.root() || !context.is_current() {
            return false;
        }
        unsafe { Native::write_initial(self.output, words) }
    }
}
