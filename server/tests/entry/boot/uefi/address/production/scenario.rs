//! UEFI workload and native observations for the Server startup profile.
use super::{MINOR, check_context, runtime, stop, stopped, time, user};
use limen_server::{
    basis::{nest::DeckPermit, pend::HoldingAccess},
    cross::custody::internal::Binding,
    entry::boot::{Installed, observer},
};

pub(super) const USER_RETURN: u64 = 0x7872;
pub(super) const CLOCK_DOMAIN: u64 = 1;

pub(super) unsafe fn installed(
    binding: Binding,
    grant: HoldingAccess<DeckPermit>,
    user: &'static mut limen_server::entry::boot::KernelRoot,
    funding: limen_server::entry::boot::Direct,
    ticks_per_second: u64,
) -> Installed<3, 2, 3, 2> {
    let image = user::image();
    unsafe {
        observer::observe(observer::Probe {
            loader: runtime::load,
            refund: runtime::refund,
            exercise: runtime::exercise_stack,
            check_context,
            stop,
            stopped,
            time,
            ticks_per_second,
            finish: runtime::finish,
            primary_stack: runtime::addresses()[1],
            peers: 1,
            peer_stack: Some(MINOR.stack_range().start),
            entry: image.entry,
            close: false,
        })
    };
    Installed {
        user,
        binding,
        grant,
        direct: funding,
        supply: unsafe { runtime::material() },
        payload: unsafe { runtime::payload(image, CLOCK_DOMAIN) },
        time,
        ticks_per_second,
    }
}
