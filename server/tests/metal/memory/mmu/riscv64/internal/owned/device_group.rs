//! The original source worker resumes pending group retirement after caller exit.
use super::*;
use core::sync::atomic::Ordering;
use limen_server::cross::custody::external;

#[inline(never)]
pub(super) fn recover(
    nest: &Nest,
    owner: &mut external::Custody,
    context: nest::DeckId,
    source: &'static external::RequesterSlot,
) -> metal::memory::mmu::external::usage::controller::peer::Binding {
    // The issuing holding has gone. The independent owner locates the original
    // live worker from Context and source records and can only advance its cleanup.
    assert_eq!(
        source.association().map(|a| a
            .filter(|a| a.context() == context)
            .map(|a| a.id().source())),
        Ok(Some(source.id()))
    );
    let recovering = source.association().unwrap().unwrap();
    assert_eq!(recovering.context(), context);
    let peer = source.observe_pair(recovering).unwrap().peer.unwrap();
    let duty = nest.exclusion_at(owner.id(), 0).unwrap().unwrap();
    assert_eq!(duty.source, source.id());
    assert_eq!(duty.projection.context(), context);
    source.begin_unbind(recovering).unwrap();
    assert_eq!(
        owner.advance_requester(recovering, source, Fast),
        Ok(external::RequesterProgress::Pending)
    );
    if device::NATIVE_RUNNING
        .iter()
        .all(|value| value.load(Ordering::Acquire))
    {
        metal::boot::treaty::write(
            "OBS nest-requester-group both native EDU RUN bits set after both submissions\n",
        );
    }
    assert_eq!(
        owner.advance_projection(duty.projection, Fast),
        Ok(ViewProgress::Pending)
    );

    super::super::smp::await_condition(
        || {
            assert_eq!(
                owner.advance_requester(recovering, source, Fast),
                Ok(external::RequesterProgress::Pending)
            );
            source.observe_pair(recovering).map(|v| v.pending) == Ok([false, true])
        },
        "primary EDU did not drain independently",
    );
    assert_eq!(
        nest.settle_requester_exclusion(duty, source),
        Err(nest::Error::Busy)
    );
    assert!(matches!(
        source.reclaim_pair::<external::Provided<metal_riscv64::mmu::iommu::Controller>>(),
        Err(nest::Error::Busy)
    ));
    assert_eq!(
        owner.advance_projection(duty.projection, Fast),
        Ok(ViewProgress::Pending)
    );
    device::PEER_HOLD_DRAIN.store(false, Ordering::Release);
    super::returned(owner, recovering, source);
    peer
}
