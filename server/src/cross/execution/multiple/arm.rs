//! Joint admission of every source, the original Tock and its Room Park.

use crate::{
    basis::{
        pend::UseTarget,
        room::{LeaveDestination, Occupancy, Room},
        sign::{Member, ObservationDeadline, ObservationId, Sign, WaitOutcome, WaitResult},
    },
    metal::{
        chrono::treaty::Deadline,
        sync::treaty::{TurnAccess, TurnMode},
    },
};

use super::super::{Current, observed::check_arm};
use super::{
    Error, Link, SOURCES, Scratch, WaitSet, WaitSource, service::check_index, source::Pending,
};

impl Current {
    /// Wait on 1 to 32 distinct sources using the given resident Tock supply.
    /// Arm protects each source, each distinct grant chain, Tock, Room and Unit
    /// together. Provision the dispatcher's actual Turn nodes for this set.
    ///
    /// # Safety
    /// Keep the original WaitSet and dispatcher serviceable, with a wake or
    /// periodic service independent of the waiting Unit. Exclude native stop
    /// and fault windows during Arm and the cooperative switch. Live values
    /// of a migratable Unit must permit resumption on a compatible Executor.
    pub unsafe fn wait_any<
        'a,
        const C: usize,
        const M: usize,
        const T: usize,
        const Q: usize,
        const W: usize,
    >(
        &self,
        set: &'static WaitSet<C, M, T, Q, W>,
        sources: &[WaitSource<'a, T, Q, W>],
    ) -> Result<WaitResult, Error> {
        wait::<C, M, T, Q, W, 0>(self, set, sources, None)
    }

    /// Add an absolute deadline in the original local clock to a direct wait.
    ///
    /// # Safety
    /// Uphold the service and switch contract of `wait_any`. Keep the original
    /// Sign and dedicated comparator serviceable through settlement.
    pub unsafe fn wait_any_until<
        'a,
        const C: usize,
        const M: usize,
        const T: usize,
        const Q: usize,
        const W: usize,
        const D: usize,
    >(
        &self,
        set: &'static WaitSet<C, M, T, Q, W>,
        sources: &[WaitSource<'a, T, Q, W>],
        sign: &'static Sign<'static, D, Occupancy>,
        deadline: Deadline<'_>,
    ) -> Result<WaitResult, Error> {
        wait(self, set, sources, Some((sign, deadline)))
    }
}

#[inline(never)]
fn wait<
    'a,
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    current: &Current,
    set: &'static WaitSet<C, M, T, Q, W>,
    sources: &[WaitSource<'a, T, Q, W>],
    deadline: Option<(&'static Sign<'static, D, Occupancy>, Deadline<'_>)>,
) -> Result<WaitResult, Error> {
    current.check_wait_context()?;
    let running = current.running()?;
    let original = running.occupancy;
    current.room.check_scope(current.units.scope)?;
    let finite = deadline
        .map(|(sign, deadline)| {
            let count = sign.clock.count_for(deadline).ok_or(Error::Timing)?;
            if count == u64::MAX || original.processor() != sign.clock.processor() {
                return Err(Error::Timing);
            }
            Ok((sign, count))
        })
        .transpose()?;
    if sources.is_empty() {
        return Err(Error::State);
    }
    if sources.len() > M.min(SOURCES) {
        return Err(Error::Capacity);
    }
    let mut preparation = set.preparation.reserve()?;
    let Scratch {
        pending,
        len,
        workspace,
    } = preparation.storage();
    for source in sources {
        let source = source.discover(current.units)?;
        if pending[..*len]
            .iter()
            .flatten()
            .any(|original| source.source.same(original.source))
        {
            return Err(Error::State);
        }
        pending[*len] = Some(source);
        *len += 1;
    }
    let mut plan = workspace.plan();
    set.plan(
        &mut plan,
        current.units,
        current.room,
        finite.map(|(sign, _)| sign),
    );
    for source in pending[..*len].iter().flatten() {
        source.plan(&mut plan)?;
    }

    let arm = plan.acquire(TurnMode::Slow, |held| {
        held.access(&set.state)
            .expect("Tock owner")
            .check_scope(current.units.scope)?;
        let continuation = check_arm(held, current, original, finite.is_some())?;
        let mut shut = None;
        let mut event = None;
        for (index, source) in pending[..*len].iter().flatten().enumerate() {
            source.admit(held)?;
            match source.source.condition(held)? {
                Some(WaitOutcome::SourceShut) => {
                    shut.get_or_insert((index, WaitOutcome::SourceShut));
                }
                Some(WaitOutcome::Event) => {
                    event.get_or_insert((index, WaitOutcome::Event));
                }
                None => {}
                _ => unreachable!("source level"),
            }
        }
        if let Some((index, outcome)) = shut.or(event) {
            return Ok(Err(WaitResult {
                outcome,
                source: Some(index as u8),
            }));
        }
        if let Some((sign, count)) = finite {
            if sign.clock.sample().ok_or(Error::Timing)?.count() >= count {
                return Ok(Err(WaitOutcome::TimedOut.into()));
            }
            check_index(held, set, sign)?;
            if !held.access(&sign.deadlines).expect("Sign").has_capacity() {
                return Err(Error::Capacity);
            }
        }
        let wait = arm_wait(held, set, current.room, original, &pending[..*len], finite)?;
        Ok(Ok((wait, continuation)))
    })??;
    drop(preparation);

    match arm {
        Err(immediate) => Ok(immediate),
        Ok((wait, continuation)) => {
            // Only the matching native Leave can make this Park settleable.
            unsafe { running.local.leave(original, continuation) };
            current.resume_with(|units| units.take_wait_result(current.unit, wait))
        }
    }
}

fn arm_wait<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
    const D: usize,
>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M, T, Q, W>,
    room: &Room,
    original: Occupancy,
    pending: &[Option<Pending<T, Q, W>>],
    finite: Option<(&Sign<'_, D, Occupancy>, u64)>,
) -> Result<ObservationId, Error> {
    let state = held.access(&set.state).expect("Tock owner");
    let wait = state.tocks.arm(set.identity(), original)?;
    let tock_use = state.tocks.use_target(wait);
    let roster = &mut state.routes[wait.slot()];
    assert_eq!(roster.len, 0);
    roster.cursor = 0;

    let prepare = (|| {
        for (index, source) in pending.iter().flatten().enumerate() {
            let member = Member {
                wait,
                index: index as u8,
            };
            let local = source.source.reserve(held, member)?;
            let roster = &mut held.access(&set.state).expect("Tock owner").routes[wait.slot()];
            roster.links[index] = Some(Link {
                source: source.source,
                local,
            });
            roster.len += 1;
            let grant = source.admit(held)?;
            let _ = source.source.prepare(held, local, grant, tock_use)?;
        }
        held.access(&room.state)
            .expect("Room")
            .request_leave(original, LeaveDestination::Observe(wait))?;
        Ok::<_, Error>(())
    })();

    if let Err(error) = prepare {
        let len = held.access(&set.state).expect("Tock owner").routes[wait.slot()].len;
        for index in 0..len {
            let link = held.access(&set.state).expect("Tock owner").routes[wait.slot()].links
                [index]
                .take()
                .expect("private source registration");
            link.source.unreserve(
                held,
                link.local,
                Member {
                    wait,
                    index: index as u8,
                },
                false,
            );
        }
        let state = held.access(&set.state).expect("Tock owner");
        state.routes[wait.slot()].len = 0;
        state.tocks.unarm(wait, original).expect("private Tock");
        return Err(error);
    }

    publish_members(held, set, pending, wait, tock_use);
    if let Some((sign, count)) = finite {
        let (state, deadlines) = held
            .access_pair(&set.state, &sign.deadlines)
            .expect("Tock and Sign");
        let registration = deadlines
            .arm_observation(original, count, wait)
            .expect("prepaid deadline");
        state
            .tocks
            .bind_deadline(
                wait,
                original,
                ObservationDeadline {
                    sign: sign.identity(),
                    registration,
                    count,
                },
            )
            .expect("original clock");
    }
    let state = held.access(&set.state).expect("Tock owner");
    state
        .tocks
        .bind_members(wait, original, pending.len() as u8, finite.is_some());
    state.scope = Some(original.unit().scope());
    Ok(wait)
}

// Keep publication's temporary grants and receipts off the reserving path
// while it checks an exact source's original authority chain.
fn publish_members<
    const C: usize,
    const M: usize,
    const T: usize,
    const Q: usize,
    const W: usize,
>(
    held: &mut TurnAccess<'_>,
    set: &WaitSet<C, M, T, Q, W>,
    pending: &[Option<Pending<T, Q, W>>],
    wait: ObservationId,
    tock_use: UseTarget,
) {
    // Each permit identifies one source and duplicate conditions were rejected.
    // The full Turn still protects every distinct preflighted grant position.
    for (index, source) in pending.iter().flatten().enumerate() {
        let link = held.access(&set.state).expect("Tock owner").routes[wait.slot()].links[index]
            .expect("preflighted source registration");
        let grant = source.admit(held).expect("preflighted grant");
        let grant = link
            .source
            .prepare(held, link.local, grant, tock_use)
            .expect("preflighted use");
        let local = link.source.publish(
            held,
            link.local,
            Member {
                wait,
                index: index as u8,
            },
            grant,
        );
        held.access(&set.state).expect("Tock owner").routes[wait.slot()].links[index] =
            Some(Link { local, ..link });
    }
}
