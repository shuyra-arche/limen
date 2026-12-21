//! Bounded command and drain contract of an actual coherent DMA source.

use limen_server::{
    basis::{mapping::Error, material::Rights},
    custody::external::{Custody, RequesterAssociation, RequesterMembers, RequesterSlot},
    utils::sync::treaty::TurnMode,
};
pub use metal::memory::access::treaty::Direction;
use metal::{
    memory::access::treaty::Drain,
    model::{ByteLength, ExternalRange},
};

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
pub unsafe trait CommandControl: Drain {
    fn supports(&self, start: u64, bytes: u64, direction: Direction) -> bool;
    /// # Safety
    /// The original active binding authorizes this request and its source.
    /// Return false for uncertain submission; the original drain still owns it.
    unsafe fn submit(&mut self, start: u64, bytes: u64, direction: Direction) -> bool;
}

pub fn rights(direction: Direction) -> Rights {
    match direction {
        Direction::ReadMemory => Rights::READ,
        Direction::WriteMemory => Rights::WRITE,
    }
}

pub fn supports<D: CommandControl>(
    source: &dyn Drain,
    range: ExternalRange,
    direction: Direction,
) -> bool {
    (source as &dyn core::any::Any)
        .downcast_ref::<D>()
        .is_some_and(|driver| driver.supports(range.start().get(), range.length().get(), direction))
}

/// # Safety
/// Only call for the exact source, range and direction admitted together.
pub unsafe fn issue<D: CommandControl>(
    source: &mut dyn Drain,
    range: ExternalRange,
    direction: Direction,
) -> bool {
    let driver = (source as &mut dyn core::any::Any)
        .downcast_mut::<D>()
        .expect("preflight checked original device");
    unsafe { driver.submit(range.start().get(), range.length().get(), direction) }
}

/// The EDU fixture sends to the primary first and skips the peer on an
/// uncertain acknowledgement. Neither policy is part of the opening.
///
/// # Safety
/// Supply the original exclusive EDU registers and coherent RAM and
/// serialize outside accesses to the buffers through independent drain.
pub unsafe fn submit<D: CommandControl>(
    owner: &mut Custody,
    original: RequesterAssociation,
    source: &'static RequesterSlot,
    bytes: ByteLength,
    direction: Direction,
    members: RequesterMembers,
    mode: TurnMode,
) -> Result<(), Error> {
    unsafe {
        owner.with_access(
            original,
            source,
            bytes,
            rights(direction),
            members,
            mode,
            |port, extent| supports::<D>(port, extent, direction),
            |primary, peer, extent| {
                for port in [primary, peer].into_iter().flatten() {
                    if !issue::<D>(port.enable()?, extent, direction) {
                        return Err(Error::State);
                    }
                }
                Ok(())
            },
        )
    }?
}
