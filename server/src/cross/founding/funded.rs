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

/// Publish a fixed-local finite Unit in T against the independently
/// published Fund on K. The founding Peer is evidence, not a future grant
/// to dispatch. This operation does not occupy or charge the Unit.
///
/// # Safety
/// Certify the supervisor function as finite and non-suspending. It must
/// preserve the approved shared mappings, stack, native profile and the
/// interrupt mask, and must fit the same Fund's original stop bound
/// together with dispatch and restoration. The supplied nonzero tail
/// bounds the entire remaining interval from final authorization to restored
/// K and a closed Meter; it is not a claim of asynchronous stopping on T.
/// The predecessor and installed
/// founding Peer must retain this exact machine state through publication.
#[cfg(limen_target)]
pub unsafe fn create_funded_peer(
    units: &UnitPool,
    room: &'static Room,
    fund: FundId,
    entry: fn() -> u64,
    tail: core::time::Duration,
    home: crate::cross::custody::internal::Binding,
    target: crate::cross::custody::internal::Binding,
    permit: crate::basis::pend::HoldingAccess<crate::basis::nest::DeckPermit>,
    installed: &crate::metal::memory::mmu::internal::SharedInstallation<'_, '_, '_>,
) -> Result<UnitId, Error> {
    unsafe {
        create_peer(
            units, room, fund, entry, tail, None, home, target, permit, installed,
        )
    }
}

/// Publish one fixed-local Unit with a recoverable timer span on the exact T
/// Peer. It uses the original K Fund and the same local timer in either root.
///
/// # Safety
/// Both roots retain the original dispatcher, trap stack, timing source, code
/// and any borrowed mappings. T retains the whole Unit stack and captured
/// values across suspension and any replacement Peer for the same binding.
/// The trusted body must satisfy the interrupt and suspension contract of
/// [create_funded]. The tail bounds entry into its covered span after the
/// final sample. The Fund's stop bounds must cover capture, K restoration,
/// and closing the original Meter, including the masked tail on normal return.
#[cfg(limen_target)]
pub unsafe fn create_preemptible_funded_peer(
    units: &UnitPool,
    room: &'static Room,
    fund: FundId,
    entry: fn() -> u64,
    tail: core::time::Duration,
    span: Range<usize>,
    home: crate::cross::custody::internal::Binding,
    target: crate::cross::custody::internal::Binding,
    permit: crate::basis::pend::HoldingAccess<crate::basis::nest::DeckPermit>,
    installed: &crate::metal::memory::mmu::internal::SharedInstallation<'_, '_, '_>,
) -> Result<UnitId, Error> {
    if span.is_empty() {
        return Err(Error::State);
    }
    unsafe {
        create_peer(
            units,
            room,
            fund,
            entry,
            tail,
            Some((span.start, span.end)),
            home,
            target,
            permit,
            installed,
        )
    }
}

#[cfg(limen_target)]
unsafe fn create_peer(
    units: &UnitPool,
    room: &'static Room,
    fund: FundId,
    entry: fn() -> u64,
    tail: core::time::Duration,
    span: Option<(usize, usize)>,
    home: crate::cross::custody::internal::Binding,
    target: crate::cross::custody::internal::Binding,
    permit: crate::basis::pend::HoldingAccess<crate::basis::nest::DeckPermit>,
    installed: &crate::metal::memory::mmu::internal::SharedInstallation<'_, '_, '_>,
) -> Result<UnitId, Error> {
    use crate::cross::continuation::FundedPeerBody;
    unsafe {
        publish_peer(
            units,
            room,
            fund,
            FundedPeerBody::Kernel(entry),
            tail,
            span,
            None,
            home,
            target,
            permit,
            installed,
        )
    }
}

/// Publish a fixed-local funded User image in T against the original K Fund.
///
/// # Safety
/// The trusted founder retains the original User code, stack and immutable
/// argument mappings through End, including on every replacement T Peer.
/// The admitted K Fund bounds cover installation, actual User entry, timer
/// capture, the protected continuation and restoration of K.
#[cfg(limen_target)]
pub unsafe fn create_funded_user_peer(
    units: &UnitPool,
    room: &'static Room,
    fund: FundId,
    image: &'static crate::metal::processor::treaty::user::Image,
    cage: crate::basis::cage::CageLocator,
    tail: core::time::Duration,
    home: crate::cross::custody::internal::Binding,
    target: crate::cross::custody::internal::Binding,
    permit: crate::basis::pend::HoldingAccess<crate::basis::nest::DeckPermit>,
    installed: &crate::metal::memory::mmu::internal::SharedInstallation<'_, '_, '_>,
) -> Result<UnitId, Error> {
    use crate::cross::continuation::FundedPeerBody;

    if !image.valid() {
        return Err(Error::State);
    }
    unsafe {
        publish_peer(
            units,
            room,
            fund,
            FundedPeerBody::User(image),
            tail,
            None,
            Some(cage),
            home,
            target,
            permit,
            installed,
        )
    }
}

#[cfg(limen_target)]
unsafe fn publish_peer(
    units: &UnitPool,
    room: &'static Room,
    fund: FundId,
    body: crate::cross::continuation::FundedPeerBody,
    tail: core::time::Duration,
    span: Option<(usize, usize)>,
    space: Option<crate::basis::cage::CageLocator>,
    home: crate::cross::custody::internal::Binding,
    target: crate::cross::custody::internal::Binding,
    permit: crate::basis::pend::HoldingAccess<crate::basis::nest::DeckPermit>,
    installed: &crate::metal::memory::mmu::internal::SharedInstallation<'_, '_, '_>,
) -> Result<UnitId, Error> {
    use crate::{
        cross::continuation::{ExecutionEntry, FundedPeerBody, FundedPeerEntry},
        metal::processor::treaty,
    };
    if !treaty::funded_peer_supported() {
        return Err(Error::Unsupported);
    }
    room.check_scope(units.scope)?;
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    let (previous, peer, native) = installed.installed_pair().ok_or(Error::Protection)?;
    if !treaty::stop_ready_in(Some(native))
        || matches!(body, FundedPeerBody::User(_)) && !treaty::user::funded_supported(native)
    {
        return Err(Error::Unsupported);
    }
    if tail.is_zero() || home.context() == target.context() || previous == native {
        return Err(Error::Protection);
    }
    let mut binding = KernelBinding::new(
        ExecutionEntry::FundedPeer(FundedPeerEntry {
            home: home.original.id,
            body,
            tail,
        }),
        Some(processor),
    );
    binding.class = Class::Funded(fund);
    binding.span = span;
    super::immediate::publish_funded_peer(
        units,
        binding,
        space,
        target,
        permit,
        super::immediate::FundedPeer {
            room,
            fund,
            home,
            previous,
            peer,
            native,
        },
    )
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
