//! Exactly two fixed initial User buffer positions of one retained root.
use super::Usage;
use crate::metal::{
    memory::mmu::{
        table::TableError,
        treaty::{Context, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{InternalAddress, PhysicalAddress, PhysicalRange};

/// One appointed startup aperture. Its addresses are not independent
/// permissions and it is never issued from a raw native root observation.
pub struct BootWords {
    root: PhysicalAddress,
    input: usize,
    output: usize,
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    /// # Safety
    /// Retain the exact noneditable initial mappings and ordinary RAM until
    /// the original Source, its Users, and native effects are retired.
    pub(crate) unsafe fn boot_words(
        &mut self,
        input: (InternalAddress, PhysicalRange),
        output: (InternalAddress, PhysicalRange),
        mode: TurnMode,
    ) -> Result<BootWords, TableError<M::Error>> {
        #[cfg(target_arch = "riscv64")]
        {
            if input.1.overlaps(output.1) {
                return Err(TableError::Scope);
            }
            let root = self
                .installed()
                .and_then(|(_, ctx)| ctx.root())
                .ok_or(TableError::State)?;
            let input = self.user_words::<2>(input.0, input.1, false, true, mode)?;
            let output = self.user_words::<5>(output.0, output.1, true, true, mode)?;
            if input < output + 40 && output < input + 16 {
                return Err(TableError::Scope);
            }
            Ok(BootWords {
                root,
                input,
                output,
            })
        }
        #[cfg(not(target_arch = "riscv64"))]
        {
            let _ = (input, output, mode);
            Err(TableError::Scope)
        }
    }
}

impl BootWords {
    pub(crate) fn accepts_input(&self, context: Context, address: u64) -> bool {
        Some(self.root) == context.root() && self.input as u64 == address
    }
    pub(crate) fn accepts_output(&self, context: Context, address: u64) -> bool {
        Some(self.root) == context.root() && self.output as u64 == address
    }

    /// # Safety
    /// Retain the real original Source and checked local execution after
    /// the Turn. No suspension can intervene before the copy.
    pub(crate) unsafe fn read(&self, context: Context) -> Option<[u64; 2]> {
        #[cfg(target_arch = "riscv64")]
        {
            use super::riscv64::user::words::{copy_profile, load_words};
            (Some(self.root) == context.root() && context.is_current() && copy_profile())
                .then(|| unsafe { load_words(self.input) })
        }
        #[cfg(not(target_arch = "riscv64"))]
        {
            let _ = context;
            None
        }
    }

    /// # Safety
    /// Same as read, for this exact originally appointed writable position.
    pub(crate) unsafe fn write<const N: usize>(&self, context: Context, words: [u64; N]) -> bool {
        if N == 0 || N > 5 {
            return false;
        }
        #[cfg(target_arch = "riscv64")]
        {
            use super::riscv64::user::words::{copy_profile, store_words};
            if Some(self.root) != context.root() || !context.is_current() || !copy_profile() {
                return false;
            }
            unsafe { store_words(self.output, words) };
            true
        }
        #[cfg(not(target_arch = "riscv64"))]
        {
            let _ = (context, words);
            false
        }
    }
}
