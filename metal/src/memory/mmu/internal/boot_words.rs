//! Exactly two fixed initial User buffer positions of one retained root.
use super::Usage;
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
        #[cfg(all(limen_target, target_arch = "riscv64"))]
        {
            if input.1.overlaps(output.1) {
                return Err(TableError::Scope);
            }
            let root = self
                .installed()
                .and_then(|(_, ctx)| ctx.root())
                .ok_or(TableError::State)?;
            let input = self.user_words::<N>(input.0, input.1, false, true, mode)?;
            let output = self.user_words::<5>(output.0, output.1, true, true, mode)?;
            if input < output + 40 && output < input + N * 8 {
                return Err(TableError::Scope);
            }
            Ok(BootWords {
                root,
                input,
                input_words: N,
                output,
            })
        }
        #[cfg(not(all(limen_target, target_arch = "riscv64")))]
        {
            let _ = (input, output, mode);
            Err(TableError::Scope)
        }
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
        #[cfg(all(limen_target, target_arch = "riscv64"))]
        {
            use super::riscv64::user::words::{copy_profile, load_words};
            (Some(self.root) == context.root() && context.is_current() && copy_profile())
                .then(|| unsafe { load_words(self.input) })
        }
        #[cfg(not(all(limen_target, target_arch = "riscv64")))]
        {
            let _ = context;
            None
        }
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
        #[cfg(all(limen_target, target_arch = "riscv64"))]
        {
            use super::riscv64::user::words::{copy_profile, store_words};
            if Some(self.root) != context.root() || !context.is_current() || !copy_profile() {
                return false;
            }
            unsafe { store_words(self.output, words) };
            true
        }
        #[cfg(not(all(limen_target, target_arch = "riscv64")))]
        {
            let _ = (context, words);
            false
        }
    }
}
