//! Program coverage and enter the exact paid Occupancy.
use super::{FundError, Reason as Error, dispatcher, settlement::vacate_funded};
use crate::cross::continuation::{ExecutionEntry, UnitPool, current::FundEntry};
use core::{num::NonZeroUsize, ops::Range};
#[cfg(limen_target)]
use {crate::cross::continuation::Current, metal::processor::treaty::MeterExit};
use {
    crate::{
        basis::{
            room::{Class, FundId, Occupancy, Room},
            sign::Sign,
        },
        cross::{
            custody::internal::Binding,
            occupancy::entry::Start,
            park::{DeadlineProgress, deadline::service_funded_deadlines},
        },
        utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
    metal::{
        chrono::treaty::Deadline,
        memory::mmu::treaty::Context as NativeContext,
        processor::treaty::{
            self, Continuation, DispatchSet, LocalExecution, Terminal, TimerRecovery,
        },
    },
};

#[cfg(limen_target)]
pub(in crate::cross) fn end(current: &Current, terminal: Terminal, value: u64) -> ! {
    end_metered(current, terminal, MeterExit::Returned(value))
}

#[cfg(limen_target)]
pub(in crate::cross) fn end_user(
    current: &Current,
    terminal: Terminal,
    end: crate::basis::unit::End,
    peer: bool,
) -> ! {
    use crate::basis::unit::{End, ExecutionCause};
    let result = match end {
        End::Returned { value } => MeterExit::Returned(value),
        End::Faulted(fault) => MeterExit::UserFault {
            pc: fault.instruction.map(|address| address.get()),
            page: fault.cause == ExecutionCause::Page,
        },
        End::Cancelled => terminal.reject(format_args!("FAIL unexpected Fund User End")),
    };
    if peer {
        end_peer(current, terminal, result);
    }
    end_metered(current, terminal, result)
}

#[cfg(limen_target)]
fn end_metered(current: &Current, terminal: Terminal, result: MeterExit) -> ! {
    let Ok(running) = current.running() else {
        terminal.reject(format_args!("FAIL Fund terminal gate"));
    };
    let Some(native) = running
        .local
        .accounting()
        .qualification()
        .map(|fund| fund.native)
    else {
        terminal.reject(format_args!("FAIL Fund terminal source"));
    };
    if !treaty::stop_ready_in(native) || !treaty::can_switch() {
        terminal.reject(format_args!("FAIL Fund terminal gate"));
    }
    let Some(context) = running.local.record_metered_exit(running.occupancy, result) else {
        terminal.reject(format_args!("FAIL Fund terminal occupation"));
    };
    unsafe { running.local.leave(running.occupancy, context) };
    terminal.reject(format_args!("FAIL Fund terminal continuation resumed"));
}

#[cfg(limen_target)]
pub(in crate::cross) fn end_peer(current: &Current, terminal: Terminal, result: MeterExit) -> ! {
    let Ok(running) = current.running() else {
        terminal.reject(format_args!("FAIL funded peer terminal gate"));
    };
    if !treaty::stop_ready_in(running.native) || !treaty::can_switch() {
        terminal.reject(format_args!("FAIL funded peer terminal profile"));
    }
    let Some(context) = running.local.record_metered_exit(running.occupancy, result) else {
        terminal.reject(format_args!("FAIL funded peer terminal occupation"));
    };
    unsafe { running.local.leave(running.occupancy, context) };
    terminal.reject(format_args!("FAIL funded peer continuation resumed"));
}

#[derive(Clone, Copy)]
enum Route {
    Local,
    #[cfg(limen_target)]
    Peer {
        home: Binding,
        target: Binding,
        peer: &'static metal::memory::mmu::internal::Peer,
    },
}

/// Confirm coverage of the original stop bound before opening the Meter.
/// The actual setting can be an earlier comparison owned by the same Timer.
pub fn enter_funded<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<Option<Occupancy>, FundError> {
    let Some((local, prepared)) = prepare_funded(units, room, dispatchers, terminal, fund, sign)?
    else {
        return Ok(None);
    };
    let outcome = prepared.enter(&local)?;
    match outcome {
        EntryOutcome::Entered(occupancy) => Ok(Some(occupancy)),
        EntryOutcome::Unused(occupancy) => {
            // An unsettled timer effect retains the original receipts
            // for a later Vacate. No other occupation may consume them.
            vacate_funded(units, room, dispatchers, fund, occupancy)?;
            Err(Error::Timing.into())
        }
        EntryOutcome::PreparationDenied(occupancy, reason) => {
            vacate_funded(units, room, dispatchers, fund, occupancy)?;
            Err(reason.into())
        }
    }
}

/// Local material after the original Charge and Meter arm together. This
/// never grants entry authority and never leaves the resident dispatcher.
struct Prepared {
    occupancy: Occupancy,
    context: &'static Continuation,
    start: Start,
    span: Option<Range<usize>>,
    native: Option<NativeContext>,
    memory: Option<Binding>,
    opens: Deadline<'static>,
    planned: Deadline<'static>,
}

enum EntryOutcome {
    Entered(Occupancy),
    Unused(Occupancy),
    PreparationDenied(Occupancy, Error),
}

/// One live Meter after Start and before the Unit's entry decision.
struct Measuring(Prepared);

fn prepare_funded<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<Option<(LocalExecution<'static, Occupancy>, Prepared)>, FundError> {
    prepare_for::<N, 5>(
        units,
        room,
        dispatchers,
        terminal,
        fund,
        sign,
        &Route::Local,
    )
}

fn prepare_for<const N: usize, const TURNS: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
    route: &Route,
) -> Result<Option<(LocalExecution<'static, Occupancy>, Prepared)>, FundError> {
    room.check_scope(units.scope).map_err(Error::from)?;
    let (processor, local) = dispatcher(room, dispatchers, fund)?;
    if !local.accounting().idle() {
        return Err(Error::Busy.into());
    }
    match service_funded_deadlines(room, dispatchers, fund, sign, NonZeroUsize::MIN)? {
        DeadlineProgress::Armed | DeadlineProgress::Idle => {}
        DeadlineProgress::Recheck | DeadlineProgress::AwaitInterrupt => {
            return Err(Error::Busy.into());
        }
    }
    let Some((candidate, period, ceiling, (opens, shuts), closes)) = room
        .state
        .acquire(|room| {
            let configuration = room.fund(processor, fund)?;
            let ceiling = configuration.schedule.ceiling;
            let Some((candidate, period)) = room.funded_candidate(processor, fund, ceiling)? else {
                return Ok::<_, crate::basis::room::Error>(None);
            };
            let window = configuration
                .schedule
                .window(fund, period)
                .ok_or(crate::basis::room::Error::Gone)?;
            Ok(Some((
                candidate,
                period,
                ceiling,
                window,
                configuration.schedule.closes(),
            )))
        })
        .map_err(Error::from)?
        .map_err(Error::from)?
    else {
        return Ok(None);
    };
    let qualification = local.accounting().qualification().ok_or(Error::State)?;
    let native = qualification.native;
    let memory: Option<Binding> = match route {
        Route::Local if native.is_none() => None,
        Route::Local => units
            .state
            .acquire(|units| {
                let (binding, _) = units.live(candidate.unit())?;
                match binding.entry {
                    ExecutionEntry::Kernel(_) | ExecutionEntry::User8004(_) => {
                        Ok::<_, Error>(binding.memory.native())
                    }
                    #[cfg(limen_target)]
                    ExecutionEntry::FundedPeer(_) => Err(Error::Unsupported),
                }
            })
            .map_err(Error::from)??,
        #[cfg(limen_target)]
        Route::Peer { home, .. } => Some(*home),
    };
    if native.is_some() != memory.is_some() {
        return Err(Error::Protection.into());
    }
    let timing = &qualification.timing;
    let stop = qualification.stop;
    let estimate = timing.sample().ok_or(Error::Timing)?;
    if !timing.in_window(estimate, opens, shuts) {
        return Err(Error::Timing.into());
    }
    let planned = timing
        .stop(estimate, shuts, ceiling, stop)
        .ok_or(Error::Timing)?;
    let prepared = (|| {
        let mut timer = local.accounting().timer().ok_or(Error::State)?;
        let clock = timing.clock();
        let target = clock.count_for(planned).ok_or(Error::Timing)?;
        let armed = timer
            .confirmed_deadline()?
            .map(|deadline| clock.count_for(deadline).ok_or(Error::Timing))
            .transpose()?;
        match armed {
            None => timer.arm_at(planned)?,
            Some(old) if old > target => timer.advance_deadline(planned)?,
            Some(_) => {}
        }
        let confirmed = timer.coverage()?;
        let occupy = |held: &mut TurnAccess<'_>| {
            if let Some(memory) = memory {
                if Some(
                    memory
                        .check_execution(held)
                        .map_err(|_| Error::Protection)?,
                ) != native
                {
                    return Err(Error::Protection);
                }
            }
            #[cfg(limen_target)]
            if let Route::Peer { target, peer, .. } = route {
                target
                    .check_peer(held, peer)
                    .map_err(super::super::Error::from)
                    .map_err(Error::from)?;
            }
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("original Fund owners");
            room.check_candidate_ready(candidate)?;
            let wait_reply = units.funded_wait_reply(candidate.unit())?;
            let (binding, context) = units.live(candidate.unit())?;
            if binding.class != Class::Funded(fund) || !binding.affinity.fixed(processor) {
                return Err(Error::Gone);
            }
            let link = memory.map(|memory| memory.original.id);
            if room.fund(processor, fund)?.link != link {
                return Err(Error::Protection);
            }
            let (span, segment) = match (route, binding.entry) {
                (Route::Local, ExecutionEntry::Kernel(_)) => {
                    if binding.memory.native().map(|memory| memory.original.id) != link {
                        return Err(Error::Protection);
                    }
                    let (begin, end) = binding.span.ok_or(Error::State)?;
                    let span = begin..end;
                    if !unsafe { local.permits_recovery_in(context, &span, native) } {
                        return Err(Error::Unsupported);
                    }
                    (Some(span), binding.extension.is_some())
                }
                #[cfg(limen_target)]
                (Route::Local, ExecutionEntry::User8004(_)) => {
                    if !native.is_some_and(treaty::user::funded_supported)
                        || binding.memory.native().map(|memory| memory.original.id) != link
                        || unsafe { context.suspended() }
                    {
                        return Err(Error::Unsupported);
                    }
                    (None, false)
                }
                #[cfg(limen_target)]
                (Route::Peer { home, target, .. }, ExecutionEntry::FundedPeer(bounded)) => {
                    if bounded.home != home.original.id
                        || binding.memory.native().map(|memory| memory.original.id)
                            != Some(target.original.id)
                    {
                        return Err(Error::Protection);
                    }
                    if bounded.tail > stop.start
                        || binding.extension.is_some()
                        || (binding.span.is_none() && unsafe { context.suspended() })
                    {
                        return Err(Error::Unsupported);
                    }
                    (binding.span.map(|(start, end)| start..end), false)
                }
                _ => return Err(Error::Unsupported),
            };
            let entry = binding.entry;
            let opening = timing.sample().ok_or(Error::Timing)?;
            if !timing.can_start(opening, opens, planned, confirmed, stop.start) {
                return Err(Error::Timing);
            }
            let occupancy = room.occupy_funded(fund, candidate, period, ceiling)?;
            // The prepaid Charge and preallocated local Meter become
            // Armed together. Dispatch can still be safely cancelled.
            local.arm_meter(occupancy);
            Ok((occupancy, context, entry, span, segment, wait_reply))
        };
        let mut workspace = TurnWorkspace::<TURNS>::new();
        let mut plan = workspace.plan();
        plan.insert(&units.state).expect("Fund Unit");
        plan.insert(&room.state).expect("Fund Room");
        if let Some(memory) = memory {
            memory.plan(&mut plan).map_err(|_| Error::Protection)?;
        }
        #[cfg(limen_target)]
        if let Route::Peer { target, .. } = route {
            target.plan(&mut plan).map_err(|_| Error::Protection)?;
        }
        Ok(plan
            .acquire(TurnMode::Slow, occupy)
            .map_err(Error::from)??)
    })();
    let (occupancy, context, entry, span, segment, wait_reply) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // No Charge or Start committed. Keep any native effect and
            // existing Sign coverage for the next dispatcher recheck.
            return Err(error);
        }
    };
    let start = Start {
        units,
        room,
        dispatchers: dispatchers.records(),
        terminal,
        entry,
        funded: Some(FundEntry {
            id: fund,
            sign: sign.identity(),
            closes,
            wait_reply,
        }),
        stoppable: false,
        segment,
    };
    drop(qualification);
    Ok(Some((
        local,
        Prepared {
            occupancy,
            context,
            start,
            span,
            native,
            memory,
            opens,
            planned,
        },
    )))
}

impl Prepared {
    fn enter(self, local: &LocalExecution<'static, Occupancy>) -> Result<EntryOutcome, FundError> {
        match self.start_meter(local) {
            Ok(open) => match open.enter(local) {
                Ok(outcome) => Ok(outcome),
                Err((error, _original)) => {
                    // No other owner can recover an unexpected native
                    // change in this immediate, fixed-local path.
                    #[cfg(limen_target)]
                    _original
                        .0
                        .start
                        .terminal
                        .reject(format_args!("FAIL Fund original preparation {error:?}"));
                    #[cfg(not(limen_target))]
                    Err(error.into())
                }
            },
            Err(occupancy) => Ok(EntryOutcome::Unused(occupancy)),
        }
    }

    fn opening(
        &self,
        local: &LocalExecution<'static, Occupancy>,
    ) -> Option<metal::chrono::treaty::Sample<'static>> {
        let qualification = local.accounting().qualification()?;
        let timing = &qualification.timing;
        let mut timer = local.accounting().timer()?;
        let confirmed = timer.coverage().ok()?;
        timing.sample().filter(|sample| {
            timing.can_start(
                *sample,
                self.opens,
                self.planned,
                confirmed,
                qualification.stop.start,
            )
        })
    }

    /// Start paid the original reservation, not the right to enter it.
    /// Recheck the retained logical source and occupancy at the final gate.
    fn check_entry(&self) -> Result<(), Error> {
        let occupancy = self.occupancy;
        let fund = self.start.funded.expect("prepared Fund").id;
        let units = self.start.units;
        let room = self.start.room;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&units.state).expect("original Unit");
        plan.insert(&room.state).expect("original Room");
        if let Some(memory) = self.memory {
            memory.plan(&mut plan).map_err(|_| Error::Protection)?;
        }
        plan.acquire(TurnMode::Slow, |held| {
            if let Some(memory) = self.memory {
                let actual = memory
                    .check_execution(held)
                    .map_err(|_| Error::Protection)?;
                if Some(actual) != self.native {
                    return Err(Error::Protection);
                }
            }
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("original Fund owners");
            room.check_funded(fund, occupancy)?;
            room.check_continuing(occupancy)?;
            let (binding, context) = units.live(occupancy.unit())?;
            let link = self.memory.map(|memory| memory.original.id);
            if binding.class != Class::Funded(fund)
                || binding.memory.native().map(|memory| memory.original.id) != link
                || room
                    .fund(binding.affinity.original().ok_or(Error::State)?, fund)?
                    .link
                    != link
                || !core::ptr::eq(context, self.context)
            {
                return Err(Error::Protection);
            }
            Ok(())
        })?
    }

    fn start_meter(
        self,
        local: &LocalExecution<'static, Occupancy>,
    ) -> Result<Measuring, Occupancy> {
        // A queued Turn release may consume the remaining Start margin.
        // Once Armed, a denial here owes a paired Unused departure.
        let opening = self.opening(local);
        if unsafe { local.start_meter(self.occupancy, self.context, self.native, opening) } {
            Ok(Measuring(self))
        } else {
            Err(self.occupancy)
        }
    }
}

impl Measuring {
    fn enter(
        self,
        local: &LocalExecution<'static, Occupancy>,
    ) -> Result<EntryOutcome, (Error, Self)> {
        // Start and final entry are not the same authorization. In
        // particular no return to a Unit or publication of a Leave may
        // escape an unconfirmed native preparation or predecessor restore.
        if !treaty::stop_ready_in(self.0.native) || !treaty::can_switch() {
            return Err((Error::Protection, self));
        }
        // The final clock sample follows the Turn release too; waiting for
        // either owner must not renew the original comparator or budget.
        let admission = self
            .0
            .check_entry()
            .and_then(|()| self.0.opening(local).map(|_| ()).ok_or(Error::Timing));
        if let Err(reason) = admission {
            let occupancy = self.0.occupancy;
            if !local.deny_metered_entry(occupancy) {
                return Err((Error::Protection, self));
            }
            Self::close(local, occupancy);
            return Ok(EntryOutcome::PreparationDenied(occupancy, reason));
        }
        let Prepared {
            occupancy,
            context,
            start,
            span,
            native,
            ..
        } = self.0;
        unsafe {
            if let Some(span) = span {
                local.enter_recoverable(
                    occupancy,
                    native,
                    TimerRecovery::Targeted(context),
                    (&raw const start).cast(),
                    span,
                );
            } else {
                #[cfg(limen_target)]
                {
                    assert!(matches!(start.entry, ExecutionEntry::User8004(_)));
                    local.enter(occupancy, native, context, (&raw const start).cast());
                }
                #[cfg(not(limen_target))]
                unreachable!("native Funded User entry")
            }
        };
        Self::close(local, occupancy);
        Ok(EntryOutcome::Entered(occupancy))
    }

    fn close(local: &LocalExecution<'static, Occupancy>, occupancy: Occupancy) {
        // Use the first ordinary sample on the restored dispatcher.
        let sample = local
            .accounting()
            .qualification()
            .and_then(|proof| proof.timing.sample());
        local.close_meter(occupancy, sample);
    }
}

#[cfg(limen_target)]
/// Run one trusted Unit through the exact published T Peer, using
/// one original K Meter. The caller settles the returned original Leave.
///
/// # Safety
/// Both roots retain the exact Dispatcher and Unit mappings, trap state
/// and local timing source. A finite body stays masked; a recoverable
/// body opens interrupts in its admitted span. The original certification
/// covers entry, the stop or masked return, and verified K restoration.
/// An unconfirmed K restoration is fatal to this dispatcher.
pub unsafe fn enter_funded_peer<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    set: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
    kernel: &mut crate::cross::custody::internal::Custody<'_, '_>,
    target: Binding,
    peer: &'static metal::memory::mmu::internal::Peer,
) -> Result<Option<Occupancy>, FundError> {
    if !treaty::funded_peer_supported() {
        return Err(Error::Unsupported.into());
    }
    let home = kernel.execution_binding();
    let Some((local, prepared)) = prepare_for::<N, 8>(
        units,
        room,
        set,
        terminal,
        fund,
        sign,
        &Route::Peer { home, target, peer },
    )?
    else {
        return Ok(None);
    };
    let occupancy = prepared.occupancy;
    let Ok(measuring) = prepared.start_meter(&local) else {
        vacate_funded(units, room, set, fund, occupancy)?;
        return Err(Error::Timing.into());
    };
    let mut installation = match unsafe { kernel.bind_successor(home, target, peer) } {
        Ok(installation) => installation,
        Err(reason) => {
            deny_after_peer(&local, occupancy, terminal);
            vacate_funded(units, room, set, fund, occupancy)?;
            return Err(super::super::Error::from(reason).into());
        }
    };
    let attempted = unsafe { installation.install() }
        .map_err(|reason| {
            Error::from(super::super::Error::from(
                crate::basis::nest::Error::Switch(reason),
            ))
        })
        .and_then(|()| {
            let (previous, installed_peer, native) =
                installation.installed_pair().ok_or(Error::Protection)?;
            if !core::ptr::eq(installed_peer, peer)
                || Some(previous) != measuring.0.native
                || !treaty::stop_ready_in(Some(native))
                || !treaty::can_switch()
            {
                return Err(Error::Protection);
            }
            measuring.0.check_peer_entry(home, target, peer, native)?;
            if let Some(span) = &measuring.0.span {
                if !unsafe { local.permits_recovery_in(measuring.0.context, span, Some(native)) } {
                    return Err(Error::Unsupported);
                }
            }
            measuring.0.opening(&local).ok_or(Error::Timing)?;
            unsafe {
                local.enter_funded_peer(
                    occupancy,
                    native,
                    measuring.0.context,
                    (&raw const measuring.0.start).cast(),
                    measuring.0.span.clone(),
                )
            };
            Ok(())
        });
    if unsafe { installation.withdraw() }.is_err() || !installation.restored_predecessor() {
        terminal.reject(format_args!(
            "FAIL original Fund K restore; occupation retained"
        ));
    }
    if let Err(reason) = attempted {
        deny_after_peer(&local, occupancy, terminal);
        vacate_funded(units, room, set, fund, occupancy)?;
        return Err(reason.into());
    }
    assert!(local.release_peer(occupancy));
    Measuring::close(&local, occupancy);
    Ok(Some(occupancy))
}

#[cfg(limen_target)]
fn deny_after_peer(
    local: &LocalExecution<'static, Occupancy>,
    occupancy: Occupancy,
    terminal: Terminal,
) {
    if !local.deny_metered_entry(occupancy) {
        terminal.reject(format_args!("FAIL original Fund preparation retained"));
    }
    Measuring::close(local, occupancy);
}

#[cfg(limen_target)]
impl Prepared {
    fn check_peer_entry(
        &self,
        home: Binding,
        target: Binding,
        peer: &metal::memory::mmu::internal::Peer,
        native: NativeContext,
    ) -> Result<(), Error> {
        let occupancy = self.occupancy;
        let fund = self.start.funded.expect("original Fund").id;
        let units = self.start.units;
        let room = self.start.room;
        let mut workspace = TurnWorkspace::<8>::new();
        let mut plan = workspace.plan();
        plan.insert(&units.state).expect("original Unit");
        plan.insert(&room.state).expect("original Room");
        home.plan(&mut plan).map_err(|_| Error::Protection)?;
        target.plan(&mut plan).map_err(|_| Error::Protection)?;
        plan.acquire(TurnMode::Slow, |held| {
            home.check_continuation(held)
                .map_err(|_| Error::Protection)?;
            target
                .check_peer(held, peer)
                .map_err(super::super::Error::from)
                .map_err(Error::from)?;
            if Some(
                home.native_held(held, false)
                    .map_err(|_| Error::Protection)?,
            ) != self.native
                || target
                    .check_execution(held)
                    .map_err(|_| Error::Protection)?
                    != native
            {
                return Err(Error::Protection);
            }
            let (units, room) = held
                .access_pair(&units.state, &room.state)
                .expect("original Fund owners");
            room.check_funded(fund, occupancy)?;
            room.check_continuing(occupancy)?;
            let (binding, context) = units.live(occupancy.unit())?;
            let ExecutionEntry::FundedPeer(entry) = binding.entry else {
                return Err(Error::Protection);
            };
            if matches!(
                entry.body,
                crate::cross::continuation::FundedPeerBody::User(_)
            ) && !treaty::user::funded_supported(native)
            {
                return Err(Error::Unsupported);
            }
            let processor = metal::processor::treaty::ProcessorId::new(occupancy.processor());
            if !binding.affinity.fixed(processor)
                || binding.class != Class::Funded(fund)
                || entry.home != home.original.id
                || room.fund(processor, fund)?.link != Some(home.original.id)
                || binding.memory.native().map(|memory| memory.original.id)
                    != Some(target.original.id)
                || !core::ptr::eq(context, self.context)
            {
                return Err(Error::Protection);
            }
            Ok(())
        })?
    }
}

native_fixture! {
    #[path = "../../../../tests/basis/execution/fund_entry.rs"]
    pub mod verification;
}
