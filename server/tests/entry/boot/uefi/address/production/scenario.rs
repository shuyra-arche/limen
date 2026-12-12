//! UEFI workload and native observations for the Server startup profile.
use super::{MINOR, check_context, runtime, stop, stopped, time, user};
use limen_server::{
    basis::{
        nest::DeckPermit,
        pend::{HoldingAccess, PendPool},
        unit::UnitPermit,
    },
    cross::custody::internal::Binding,
    entry::boot::{Installed, Payload, observer},
    units::request::Grant,
};

pub(super) const USER_RETURN: u64 = 0x7872;
pub(super) const CLOCK_DOMAIN: u64 = 1;

pub(super) struct Funding {
    pub(super) routes: &'static PendPool<Grant>,
    pub(super) units: &'static PendPool<UnitPermit>,
}

pub(super) unsafe fn installed(
    binding: Binding,
    grant: HoldingAccess<DeckPermit>,
    funding: Funding,
    ticks_per_second: u64,
) -> Installed<3, 2, 3, 2> {
    let image = user::image();
    unsafe {
        observer::observe(observer::Probe {
            check_context,
            stop,
            stopped,
            time,
            ticks_per_second,
            finish: guest::finish,
            primary_stack: runtime::addresses()[1],
            peers: 1,
            peer_stack: Some(MINOR.stack_range().start),
            entry: image.entry,
            close: false,
        })
    };
    Installed {
        binding,
        grant,
        supply: unsafe { runtime::material(funding.routes, funding.units) },
        payload: Payload {
            image,
            work: observer::work_entry,
            manifest: &limen_treaty::manifest::EMPTY,
            clock_domain: CLOCK_DOMAIN,
        },
        time,
        ticks_per_second,
    }
}
