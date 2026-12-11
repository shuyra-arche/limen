//! Owned pages for the admitted 32-bit stage-two walk, starting at L1.

use super::{
    Context, Controller, Error,
    translation::{Access, Format},
};
use crate::metal::memory::mmu::external::{
    table::{Format as TableFormat, LeafAccess},
    usage::TreeBinding,
};
use limen_treaty::model::PhysicalAddress;

unsafe impl TableFormat for Format {
    fn levels(self) -> usize {
        3
    }

    fn entries(self, level: usize) -> usize {
        // The L1 index has just two bits in the admitted 32-bit IPA space.
        if level == 2 { 4 } else { 512 }
    }

    fn accepts_iova(self, address: u64) -> bool {
        u32::try_from(address).is_ok()
    }

    fn table_page(self, address: u64) -> bool {
        self.branch(PhysicalAddress::new(address)).is_ok()
    }

    fn branch_word(self, level: usize, child: u64) -> Option<u64> {
        match level {
            1 | 2 => self.branch(PhysicalAddress::new(child)).ok(),
            _ => None,
        }
    }

    fn leaf_word(self, frame: u64, access: LeafAccess) -> Option<u64> {
        self.leaf(
            PhysicalAddress::new(frame),
            match access {
                LeafAccess::Read => Access::Read,
                LeafAccess::Write => Access::Write,
                LeafAccess::ReadWrite => Access::ReadWrite,
            },
        )
        .ok()
    }

    unsafe fn publish(self, bytes: *const u8, length: usize) {
        #[cfg(all(limen_target, target_arch = "aarch64"))]
        {
            use core::arch::asm;
            let ctr: usize;
            unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack)) };
            let line = 4 << ((ctr >> 16) & 15);
            let start = bytes.addr();
            for address in ((start & !(line - 1))..start + length).step_by(line) {
                unsafe { asm!("dc cvac, {}", in(reg) address, options(nostack)) };
            }
            unsafe { asm!("dsb sy", options(nostack)) };
        }
        // Synthetic formats on other targets have no native SMMU producer.
        #[cfg(not(all(limen_target, target_arch = "aarch64")))]
        let _ = (bytes, length);
    }
}

// The stream table, admitted stage-two format and VMID bound the context.
unsafe impl TreeBinding for Controller<'_> {
    type Format = Format;

    fn tree_context(
        &self,
        format: Format,
        root: u64,
        requester: u32,
        tag: u32,
    ) -> Result<Context, Error> {
        if self.format()? != format
            || !format.table_page(root)
            || requester >= 1 << self.bindings.table().bits
        {
            return Err(Error::Rejected);
        }
        let vmid = u8::try_from(tag).map_err(|_| Error::Rejected)?;
        Ok(Context {
            stream: requester,
            root: PhysicalAddress::new(root),
            vmid,
        })
    }

    fn busy() -> Error {
        Error::Busy
    }
    fn stale() -> Error {
        Error::Stale
    }
}
