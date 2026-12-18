//! Original funded Executor participation and finite period supply.
use core::{ptr, time::Duration};
use {
    crate::{
        basis::{
            room::{FundId, Occupancy, PeriodKey, PeriodSettlement, Room, Schedule},
            sign::{Sign, SignId},
        },
        cross::{
            continuation::check_dispatchers,
            custody::internal::Binding,
            occupancy::charge::{FundError, Reason as Error, dispatcher},
            participation::qualify_attachment,
        },
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::{
        chrono::treaty::{Deadline, LocalTiming, StopBounds},
        interrupt::treaty::{StopFailure, StopTimer},
        processor::treaty::{self, DispatchSet},
    },
};

pub struct FundConfig<'clock> {
    /// First certified ordinary window. The supplied record count fixes the
    /// number of contiguous equal-width windows at this original quota.
    pub opens: Deadline<'clock>,
    pub shuts: Deadline<'clock>,
    pub quota: Duration,
    pub ceiling: Duration,
    pub stop: metal::chrono::treaty::StopBounds,
}

/// Rejection leaves the original comparator and its effects with the caller.
pub struct FundEstablishFailure<'clock> {
    pub timer: &'clock mut dyn StopTimer<Failure = StopFailure>,
    pub periods: &'static mut [Option<PeriodSettlement>],
    pub reason: FundError,
}

impl core::fmt::Debug for FundEstablishFailure<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.reason.fmt(formatter)
    }
}

/// Linear supplies and proofs for one unaccepted funded participation.
pub struct PreparedFund<'clock> {
    timing: LocalTiming<'clock>,
    schedule: Schedule<'clock>,
    stop: StopBounds,
    periods: &'static mut [Option<PeriodSettlement>],
    comparator: &'clock mut dyn StopTimer<Failure = StopFailure>,
    sign: SignId,
}

impl<'clock> PreparedFund<'clock> {
    /// Bind the original local clock, resident Sign and settled comparator.
    ///
    /// # Safety
    /// The trusted platform must reserve this processor's funded execution
    /// supply and comparator for every supplied window and connect the
    /// original Timer Hook to the funded dispatcher. The borrowed source and
    /// Sign must remain resident; only the original dispatcher and its
    /// non-nested receiver access them. Keep the actual timer routing,
    /// priority, and interrupt profile qualified for the entire admission.
    /// No other enabled interrupt may bypass this bounded stop contract.
    /// The caller certifies the whole finite schedule, including its quota
    /// per window and the resources to service Sign across boundaries.
    /// Supply timing bounds for this exact machine, IRQ configuration,
    /// permitted native spans and Rust entry and exit tails.
    /// Account for programming, delivery and masking,
    /// the machine switch, and the final meter read. A nominal frequency
    /// or observed emulator timing does not establish those bounds.
    pub unsafe fn new<const N: usize>(
        timer: &'clock mut dyn StopTimer<Failure = StopFailure>,
        timing: LocalTiming<'clock>,
        config: FundConfig<'clock>,
        sign: &'clock Sign<'clock, N, Occupancy>,
        periods: &'static mut [Option<PeriodSettlement>],
    ) -> Result<Self, FundEstablishFailure<'clock>> {
        let schedule = Schedule::new(
            &timing,
            config.opens,
            config.shuts,
            config.quota,
            config.ceiling,
            periods,
        );
        let result = if !ptr::eq(timer.clock(), timing.clock())
            || !ptr::eq(sign.clock, timing.clock())
            || schedule.is_none()
        {
            Err(Error::Timing.into())
        } else {
            match timer.confirmed_deadline() {
                Ok(None) => Ok(()),
                Ok(Some(_)) => Err(Error::Busy.into()),
                Err(error) => Err(error.into()),
            }
        };
        if let Err(reason) = result {
            return Err(FundEstablishFailure {
                timer,
                periods,
                reason,
            });
        }
        Ok(Self {
            timing,
            schedule: schedule.expect("checked original Room schedule"),
            stop: config.stop,
            periods,
            comparator: timer,
            sign: sign.identity(),
        })
    }

    /// Abandon unaccepted admission and return its original linear supplies.
    pub fn return_supply(
        self,
    ) -> (
        &'clock mut dyn StopTimer<Failure = StopFailure>,
        &'static mut [Option<PeriodSettlement>],
    ) {
        (self.comparator, self.periods)
    }
}

/// Attachment rejection retains every original unconsumed supply.
pub struct FundAttachFailure {
    pub prepared: PreparedFund<'static>,
    pub reason: FundError,
}

impl core::fmt::Debug for FundAttachFailure {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.reason.fmt(formatter)
    }
}

pub fn attach_fund(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    prepared: PreparedFund<'static>,
) -> Result<FundId, FundAttachFailure> {
    attach(room, dispatchers, prepared, None)
}

/// Attach a fixed-local Fund to the exact already-installed original Deck.
///
/// # Safety
/// In addition to PreparedFund's actual timing and stop proof, the trusted
/// caller retains the exact logical/physical installation, resident
/// dispatcher, native vector and all authorised spans until Fund retirement.
/// A different root or reused physical address does not authorize a charge.
pub unsafe fn attach_fund_in_deck(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    prepared: PreparedFund<'static>,
    binding: Binding,
) -> Result<FundId, FundAttachFailure> {
    attach(room, dispatchers, prepared, Some(binding))
}

fn attach(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    prepared: PreparedFund<'static>,
    binding: Option<Binding>,
) -> Result<FundId, FundAttachFailure> {
    let located = if binding.is_some() {
        (|| {
            check_dispatchers(room, dispatchers).map_err(|_| super::Error::Protection)?;
            let local = dispatchers.resident_dispatcher()?;
            if crate::utils::sync::treaty::turn_capacity().ok_or(super::Error::Protection)?
                < room.settlement_nodes
            {
                return Err(super::Error::Capacity);
            }
            Ok(local)
        })()
    } else {
        qualify_attachment(room, dispatchers)
    };
    let (processor, local) = match located {
        Ok(local) => local,
        Err(reason) => {
            use super::Error as Attach;
            let reason = match reason {
                Attach::Acquire(error) => error.into(),
                Attach::Busy => Error::Busy,
                Attach::Capacity => Error::Capacity,
                Attach::IdentityExhausted => Error::IdentityExhausted,
                Attach::Gone => Error::Gone,
                Attach::Protection => Error::Protection,
                Attach::Unsupported => Error::Unsupported,
                Attach::Room(error) => error.into(),
            };
            return Err(FundAttachFailure {
                prepared,
                reason: reason.into(),
            });
        }
    };
    if processor.get() != prepared.timing.clock().processor() {
        return Err(FundAttachFailure {
            prepared,
            reason: Error::Protection.into(),
        });
    }
    if !local.accounting().available() {
        return Err(FundAttachFailure {
            prepared,
            reason: Error::Busy.into(),
        });
    }
    let mut original = Some(prepared);
    let mut workspace = TurnWorkspace::<4>::new();
    let mut plan = workspace.plan();
    let planned = plan.insert(&room.state).is_ok()
        && binding.is_none_or(|binding| binding.plan(&mut plan).is_ok());
    if !planned {
        return Err(FundAttachFailure {
            prepared: original.take().expect("unaccepted Fund"),
            reason: Error::Capacity.into(),
        });
    }
    let result = plan.acquire(TurnMode::Slow, |held| {
        let native = binding
            .map(|binding| binding.check_admission(held))
            .transpose()
            .map_err(|_| Error::Protection)?;
        if native.is_some_and(|context| context.processor() != processor.get())
            || !treaty::stop_ready_in(native)
        {
            return Err(Error::Protection);
        }
        let state = held.access(&room.state).expect("original Room");
        let position = state.attachment_position(processor).map_err(Error::from)?;
        let id = room.fund_identity(position);
        let prepared = original.take().expect("original unaccepted Fund");
        let link = binding.map(|binding| binding.link());
        if link.is_some() {
            state.attach_fund_in(
                processor,
                id,
                prepared.schedule,
                prepared.sign,
                prepared.periods,
                link,
            );
        } else {
            state.attach_fund(
                processor,
                id,
                prepared.schedule,
                prepared.sign,
                prepared.periods,
            );
        }
        local
            .accounting()
            .attach(prepared.comparator, prepared.timing, prepared.stop, native);
        Ok(id)
    });
    match result {
        Ok(Ok(id)) => Ok(id),
        Ok(Err(error)) => Err(FundAttachFailure {
            prepared: original.expect("unaccepted Fund"),
            reason: error.into(),
        }),
        Err(error) => Err(FundAttachFailure {
            prepared: original.expect("unaccepted Fund"),
            reason: Error::from(error).into(),
        }),
    }
}

/// Close this funded participation to new Unit admissions. Units admitted
/// before this transition retain their original schedule, quota and Sign.
pub fn begin_fund_detach(room: &Room, fund: FundId) -> Result<(), FundError> {
    room.state
        .acquire(|state| state.begin_fund_detach(fund))
        .map_err(Error::from)?
        .map_err(Error::from)?;
    Ok(())
}

/// Linear supplies released by the original funded dispatcher. Each closed
/// period record retains its immutable account until its owner reuses it.
pub struct DetachedFund {
    pub comparator: &'static mut dyn StopTimer<Failure = StopFailure>,
    pub periods: &'static mut [Option<PeriodSettlement>],
}

/// Retire a fully settled finite schedule on its original dispatcher.
/// A live admission, outstanding Charge, unsettled timer or Sign registration
/// retains the original Fund and all its supplies for a later retry.
pub fn detach_fund<const N: usize>(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> Result<DetachedFund, FundError> {
    let (processor, local) = dispatcher(room, dispatchers, fund)?;
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    plan.insert(&room.state).expect("Room owner");
    plan.insert(&sign.deadlines).expect("Sign owner");
    let detached = plan
        .acquire(TurnMode::Slow, |held| -> Result<_, FundError> {
            let (room, deadlines) = held
                .access_pair(&room.state, &sign.deadlines)
                .expect("Room and Sign");
            if room.fund(processor, fund).map_err(Error::from)?.sign != sign.identity() {
                return Err(Error::Timing.into());
            }
            room.check_fund_detach(processor, fund)
                .map_err(Error::from)?;
            if deadlines.earliest().is_some()
                || deadlines.due().is_some()
                || deadlines.mixed()
                || local.running().is_some()
                || local.stopped().is_some()
                || !local.accounting().idle()
            {
                return Err(Error::Busy.into());
            }
            {
                let timer = local.accounting().timer().ok_or(Error::Gone)?;
                if timer.pending_effect()?.is_some() || timer.confirmed_deadline()?.is_some() {
                    return Err(Error::Busy.into());
                }
            }
            let periods = room
                .detach_fund(processor, fund)
                .expect("Fund checked under this Turn");
            let comparator = local.accounting().detach();
            Ok(DetachedFund {
                comparator,
                periods,
            })
        })
        .map_err(Error::from)??;
    Ok(detached)
}

/// Close the exact old window after its boundary is reached and its
/// execution and charge are settled. Open the next pre-admitted window,
/// if any; the final close exhausts the finite schedule.
/// Neither the original Sign registrations nor the Timer are changed.
pub fn advance_funded_period(
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    fund: FundId,
    expected: PeriodKey,
) -> Result<PeriodSettlement, FundError> {
    let (processor, local) = dispatcher(room, dispatchers, fund)?;
    if !local.accounting().idle() {
        return Err(Error::Busy.into());
    }
    let qualification = local.accounting().qualification().ok_or(Error::State)?;
    let timing = &qualification.timing;
    Ok(room
        .state
        .acquire(|room| {
            if room.funded_period(processor, fund)? != expected {
                return Err(crate::basis::room::Error::Gone);
            }
            let (_, shuts) = room
                .fund(processor, fund)?
                .schedule
                .window(fund, expected)
                .ok_or(crate::basis::room::Error::Gone)?;
            let sample = timing.sample().ok_or(crate::basis::room::Error::Timing)?;
            if !timing.reached(sample, shuts) {
                return Err(crate::basis::room::Error::Timing);
            }
            room.advance_period(processor, fund, expected)
        })
        .map_err(Error::from)?
        .map_err(Error::from)?)
}
