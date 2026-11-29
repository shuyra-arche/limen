//! Resident device directory geometry, entry publication and denial.

use super::{Error, binding::Context, translation::Format};

const DENY: [u64; 4] = [3 | (1 << 9), 0, 0, 0];

/// A qualified translating DTE; the directory retains publication responsibility.
pub(super) struct Entry([u64; 4]);

/// Resident, naturally aligned device table covering every 16-bit DeviceID.
#[repr(C, align(4096))]
pub struct Table([[u64; 4]; 65536]);

impl Table {
    /// V and TV are set with a nonzero mode but no read or write permission.
    pub const DENIED: Self = Self([DENY; 65536]);

    /// Publish the original qualified DTE while the requester is quiesced.
    pub(super) fn publish(&mut self, requester: u16, entry: Entry) {
        let target = &mut self.0[usize::from(requester)];
        target[1] = entry.0[1];
        target[0] = entry.0[0];
    }

    /// Block this requester before issuing its original invalidation batch.
    pub(super) fn deny(&mut self, requester: u16) {
        self.0[usize::from(requester)] = DENY;
    }

    #[cfg(test)]
    pub(super) fn reset_denied(&mut self) {
        self.0.fill(DENY);
    }

    #[cfg(test)]
    pub(super) fn is_denied(&self, requester: u16) -> bool {
        self.0[usize::from(requester)] == DENY
    }
}

impl Context {
    /// Qualify the supplied root and encode the requester's DTE.
    pub(super) fn device_entry(self) -> Result<Entry, Error> {
        if self.domain == 0 {
            return Err(Error::Address);
        }
        let root = Format::new(self.levels)
            .and_then(|format| format.root(self.root))
            .ok_or(Error::Address)?;
        Ok(Entry([root, u64::from(self.domain), 0, 0]))
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/metal/memory/mmu/x86_64/external/amdvi/directory.rs"]
mod tests;
