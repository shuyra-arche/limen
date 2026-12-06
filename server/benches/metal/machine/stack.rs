//! Native stack-touch measurement for an explicitly selected owner workload.
use core::{fmt::Write, ops::Range};

const MARK: u8 = 0xa7;
const GUARD: usize = 256;

pub struct Watermark {
    original: Range<usize>,
    painted_end: usize,
}

impl Watermark {
    /// # Safety
    /// This is the exclusively owned, downward-growing original executor
    /// stack. No independent executor may touch it during the measurement.
    /// The current live stack frames and their guard are left untouched.
    #[inline(never)]
    pub unsafe fn paint(original: Range<usize>) -> Self {
        let pointer: usize;
        #[cfg(target_arch = "riscv64")]
        unsafe {
            core::arch::asm!("mv {}, sp", out(reg) pointer, options(nomem, nostack, preserves_flags));
        }
        #[cfg(target_arch = "aarch64")]
        unsafe {
            core::arch::asm!("mov {}, sp", out(reg) pointer, options(nomem, nostack, preserves_flags));
        }
        #[cfg(target_arch = "x86_64")]
        unsafe {
            core::arch::asm!("mov {}, rsp", out(reg) pointer, options(nomem, nostack, preserves_flags));
        }
        assert!(original.contains(&pointer));
        let painted_end = pointer.checked_sub(GUARD).expect("measurement guard");
        assert!(original.start < painted_end);
        for address in original.start..painted_end {
            unsafe {
                (address as *mut u8).write_volatile(MARK);
            }
        }
        Self {
            original,
            painted_end,
        }
    }

    /// Report the deepest changed byte in the real stack allocation. This is
    /// an observed touch high-water mark, not a bound on unexecuted paths or
    /// stack space reserved by a frame but never written. The original
    /// extent must still be resident and exclusively owned when observed.
    #[inline(never)]
    pub fn report(&self, workload: &str) {
        let first_changed = (self.original.start..self.painted_end)
            .find(|address| unsafe { (*address as *const u8).read_volatile() != MARK })
            .unwrap_or(self.painted_end);
        let untouched = first_changed - self.original.start;
        let used = self.original.end - first_changed;
        let mut output = limen_server::metal::platform::boot::treaty::console()
            .expect("original target console");
        writeln!(
            output,
            "stack,{workload},budget={},touched={},untouched={},painted={}",
            self.original.len(),
            used,
            untouched,
            self.painted_end - self.original.start
        )
        .unwrap();
        assert!(
            untouched != 0,
            "original stack measurement reached its lower bound"
        );
    }
}
