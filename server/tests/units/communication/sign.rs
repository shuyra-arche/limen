//! Native guest only. Hold the Tick's sole real reservation across one
//! admission without retaining the Tick lock or using the provider's Tock.
use super::{Member, SignProvider, Tocks, TurnMode, TurnWorkspace, WaitSetId};

impl SignProvider<1> {
    pub fn with_full_tick(&'static self, admit: impl FnOnce()) {
        let super::Source::Tick(tick) = self.source else {
            panic!("Tick fixture")
        };
        let mut waits = Tocks::<(), 1>::new();
        let identity = WaitSetId(core::ptr::from_ref(&waits).addr());
        let wait = waits.arm(identity, ()).unwrap();
        let member = Member { wait, index: 0 };
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        tick.plan(&mut plan);
        let reservation = plan
            .acquire(TurnMode::Fast, |held| {
                tick.reserve_observation(held, member).unwrap()
            })
            .unwrap();
        admit();
        let mut plan = work.plan();
        tick.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            tick.observation_table(held).rollback(reservation, member);
        })
        .unwrap();
        waits.unarm(wait, ()).unwrap();
    }
}
