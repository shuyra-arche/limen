//! Bounded command and drain contract of an actual coherent DMA source.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    ReadMemory,
    WriteMemory,
}

/// Independent control of one exclusive, coherent source. Each operation is
/// bounded and runs independently of the consumer's publication and resource locks.
///
/// # Safety
/// Keep the original registers, clocks, power and drain path live until
/// detached. Exclude other command issuers, autonomous accesses, ATS and
/// bypass paths. An accepted request may touch only the specified bytes
/// in its permitted direction. `drained` returning true proves that this
/// source can no longer issue for the request and all its reads, writes,
/// caches and fabric effects have settled, including after partial submission.
/// If the platform cannot prove this it must keep reporting pending.
pub unsafe trait CommandControl {
    fn supports(&self, start: u64, bytes: u64, direction: Direction) -> bool;
    /// # Safety
    /// The original active binding authorizes this request and its source.
    /// Return false for uncertain submission; the original drain still owns it.
    unsafe fn submit(&mut self, start: u64, bytes: u64, direction: Direction) -> bool;
    fn drained(&mut self) -> bool;
}
