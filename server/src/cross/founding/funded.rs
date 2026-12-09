//! Form the appointed Unit against its exact admitted Fund.
use crate::cross::continuation::{Entry, KernelBinding, UnitPool, check_funded_local};
use core::ops::Range;

use super::{Error, immediate::publish_unit};
use crate::{
    basis::{
        room::{Class, FundId, Room},
        unit::{KernelProfile, UnitId},
    },
    metal::processor::treaty::{
        ProcessorId,
        extension::{ClaimError, Supply},
    },
};

/// A funded Unit uses the exact Timer profile for every admission.
///
/// # Safety
/// In addition to the fixed-local kernel entry requirements, the entry
/// must enable IRQs only within the approved resident native span,
/// with publication ordered before enabling delivery. It must close
/// that span with IRQs masked. Every live value at an interrupted PC
/// must permit suspension and later resumption on this same processor.
/// While masked, the start and exit paths must fit the Fund's certified
/// bounds. The span may not take ordinary locks or alter machine setup.
pub unsafe fn create_funded(
    units: &UnitPool,
    room: &Room,
    fund: FundId,
    entry: Entry,
    span: Range<usize>,
) -> Result<UnitId, Error> {
    let affinity = funded_processor(units, room, fund)?;
    if span.is_empty() {
        return Err(Error::State);
    }
    let mut binding = KernelBinding::new(
        crate::cross::continuation::ExecutionEntry::Kernel(entry),
        Some(affinity),
    );
    binding.class = Class::Funded(fund);
    binding.span = Some((span.start, span.end));
    publish_unit(units, binding)
}

/// Publish one fixed-local funded Kernel span on the original certified root.
///
/// # Safety
/// The exact installed translation, trusted entry, native stack and stop
/// span satisfy create_funded and the original rooted Fund's timing bounds.
pub unsafe fn create_funded_in_context(
    units: &UnitPool,
    room: &Room,
    fund: FundId,
    entry: Entry,
    span: Range<usize>,
    native: crate::cross::custody::internal::Binding,
    permit: crate::basis::pend::HoldingAccess<crate::basis::nest::DeckPermit>,
) -> Result<UnitId, Error> {
    use crate::metal::processor::treaty;
    if span.is_empty() {
        return Err(Error::State);
    }
    room.check_scope(units.scope)?;
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let context = native.native()?;
    if !treaty::stop_ready_in(Some(context)) {
        return Err(Error::Unsupported);
    }
    if room
        .state
        .acquire(|room| room.fund(processor, fund).map(|assigned| assigned.link))??
        != Some(native.original.id)
    {
        return Err(Error::Unsupported);
    }
    let mut binding = KernelBinding::new(
        crate::cross::continuation::ExecutionEntry::Kernel(entry),
        Some(processor),
    );
    binding.class = Class::Funded(fund);
    binding.span = Some((span.start, span.end));
    super::immediate::publish_funded_context(units, binding, native, permit)
}

/// Admit the original native segment under this Fund's recoverable span.
///
/// # Safety
/// In addition to `create_funded` and `create_segment`, the certified
/// bounds cover the Unit's whole masked prefix and tail, all possible
/// first-use initialization, and complete native save and restore. The
/// body does not invoke Pause. The certified IRQ range is exactly the
/// range on the supplied native segment.
pub unsafe fn create_funded_segment(
    units: &UnitPool,
    room: &Room,
    fund: FundId,
    entry: Entry,
    supply: &'static Supply,
) -> Result<UnitId, Error> {
    let processor = funded_processor(units, room, fund)?;
    let span = supply.recovery().ok_or(Error::Unsupported)?;
    let lease = supply.claim(processor).map_err(|error| match error {
        ClaimError::Busy => Error::Busy,
        ClaimError::Processor => Error::Unsupported,
    })?;
    let mut binding = KernelBinding::new(
        crate::cross::continuation::ExecutionEntry::Kernel(entry),
        Some(processor),
    );
    binding.class = Class::Funded(fund);
    binding.span = Some(span);
    binding.extension = Some(lease);
    publish_unit(units, binding)
}

fn funded_processor(units: &UnitPool, room: &Room, fund: FundId) -> Result<ProcessorId, Error> {
    let processor = check_funded_local()?;
    room.check_scope(units.scope)?;
    // The installed Nest profile has not admitted the funded stop path.
    if units.profile == KernelProfile::Context {
        return Err(Error::Unsupported);
    }
    room.state
        .acquire(|room| room.fund(processor, fund).map(|_| ()))??;
    Ok(processor)
}
