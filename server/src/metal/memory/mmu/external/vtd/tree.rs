//! Legacy three-level second-level tables for an admitted VT-d controller.

use super::{Controller, Error, binding::Context, translation::Format};
use crate::metal::memory::mmu::external::{
    table::{Format as TableFormat, LeafAccess},
    usage::TreeBinding,
};
use limen_treaty::model::PhysicalAddress;

// The legacy context selects AW=1 and publishes a three-level walk without
// hardware-managed accessed/dirty bits. Its second-level read and write
// permissions are independent. All owned leaves are 4 KiB.
unsafe impl TableFormat for Format {
    fn levels(self) -> usize {
        3
    }

    fn accepts_iova(self, address: u64) -> bool {
        address < 1 << 39
    }

    fn table_page(self, address: u64) -> bool {
        self.page(PhysicalAddress::new(address)).is_some()
    }

    fn branch_word(self, level: usize, child: u64) -> Option<u64> {
        match level {
            1 | 2 => self.table_entry(PhysicalAddress::new(child)),
            _ => None,
        }
    }

    fn leaf_word(self, frame: u64, access: LeafAccess) -> Option<u64> {
        let frame = PhysicalAddress::new(frame);
        match access {
            LeafAccess::Read => self.read_only_leaf(frame),
            LeafAccess::Write => Some(self.page(frame)? | 2),
            LeafAccess::ReadWrite => self.writable_leaf(frame),
        }
    }

    unsafe fn publish(self, bytes: *const u8, length: usize) {
        unsafe { self.visibility.publish_bytes(bytes, length) };
    }
}

// The original unit admits the format, encodable root and domain before
// publication. Native binding checks the requester's actual routing.
unsafe impl TreeBinding for Controller<'_> {
    type Format = Format;

    fn tree_context(
        &self,
        format: Format,
        root: u64,
        requester: u32,
        tag: u32,
    ) -> Result<Context, Error> {
        if self.format39() != Some(format) {
            return Err(Error::Unsupported);
        }
        let requester = u16::try_from(requester).map_err(|_| Error::Unsupported)?;
        let domain = u16::try_from(tag).map_err(|_| Error::Unsupported)?;
        let root = PhysicalAddress::new(root);
        if format.context_entry(root, domain).is_none() || self.storage.contains_root(root) {
            return Err(Error::Root);
        }
        Ok(Context {
            requester,
            domain,
            root,
        })
    }

    fn busy() -> Error {
        Error::Occupied
    }

    fn stale() -> Error {
        Error::Stale
    }
}
