//! First fixed-local User execution. The original Unit owns its control
//! sequence and uses the same Room and native destruction boundary.

use crate::utils::identity::treaty::Sequence;
use core::num::NonZeroU64;

use {
    limen_treaty::{
        control::{Control, DecodeError, decode},
        reply::{Phase, Tag, Transport},
    },
    metal::model::InternalAddress,
};

use {
    crate::basis::{
        room::Class,
        unit::{End, ExecutionCause, ExecutionFault, FaultReason},
    },
    metal::processor::treaty::{
        self, Continuation, MeterExit, Terminal,
        user::{self, FundedStep},
    },
};

use super::{Current, Error, ExecutionEntry, current::Running, with_unit_room};

enum Yield {
    Vacant(u64),
    Retained(NonZeroU64),
}

impl Yield {
    fn watermark(&self) -> u64 {
        match *self {
            Self::Vacant(last) => last,
            Self::Retained(sequence) => sequence.get(),
        }
    }

    fn publish(&mut self, sequence: NonZeroU64) -> Result<(), Transport> {
        match Sequence::classify(self.watermark(), sequence.get()) {
            Sequence::Invalid => return Err(Transport::InvalidSequence),
            Sequence::Current if matches!(self, Self::Retained(_)) => {
                return Err(Transport::AlreadyPublished);
            }
            Sequence::Past | Sequence::Current => return Err(Transport::Expired),
            Sequence::Next if matches!(self, Self::Retained(_)) => return Err(Transport::Busy),
            Sequence::Next => {}
        }
        *self = Self::Retained(sequence);
        Ok(())
    }

    fn observe(&self, sequence: NonZeroU64) -> Result<Phase, Transport> {
        match *self {
            Self::Retained(original) if original == sequence => Ok(Phase::Done),
            _ if sequence.get() > self.watermark() => Err(Transport::InvalidSequence),
            _ => Err(Transport::Expired),
        }
    }

    fn forget(&mut self, sequence: NonZeroU64) -> Result<Phase, Transport> {
        self.observe(sequence)?;
        *self = Self::Vacant(sequence.get());
        Ok(Phase::Forgotten)
    }
}

fn reply(result: Result<Phase, Transport>) -> [u64; 3] {
    let tag = match result {
        Ok(phase) => Tag::new(Transport::Ok, phase),
        Err(error) => Tag::new(error, Phase::Unobserved),
    };
    [tag.encode(), 0, 0]
}

fn fault(pc: Option<u64>) -> End {
    End::Faulted(ExecutionFault {
        instruction: pc.map(InternalAddress::new),
        cause: ExecutionCause::Other,
        reason: FaultReason::NoRecoveryPath,
    })
}

fn funded_execution<'a>(
    current: &'a Current,
    continuing: bool,
) -> Result<(Running<'a>, &'static Continuation), Error> {
    let fund = current.fund_entry().ok_or(Error::Unsupported)?;
    let running = current.running()?;
    let occupancy = running.occupancy;
    if !running.native.is_some_and(user::funded_supported) || !treaty::can_switch() {
        return Err(Error::Protection);
    }
    let context = with_unit_room(current.units, current.room, |units, room| {
        room.check_funded(fund.id, occupancy)?;
        if continuing {
            room.check_continuing(occupancy)?;
        }
        let (binding, context) = units.live(occupancy.unit())?;
        let user = match binding.entry {
            ExecutionEntry::User8004(_) => true,
            ExecutionEntry::FundedPeer(peer) => {
                matches!(peer.body, super::FundedPeerBody::User(_))
            }
            _ => false,
        };
        if !user
            || binding.class != Class::Funded(fund.id)
            || !running.local.on_stack(units.stack_range(occupancy.unit())?)
        {
            return Err(Error::Protection);
        }
        Ok(context)
    })?;
    Ok((running, context))
}

pub(in crate::cross) fn run(
    current: &mut Current,
    program: super::UserProgram,
    terminal: Terminal,
) -> End {
    let image = program.image;
    let funded = current.is_funded();
    let context = if funded {
        funded_execution(current, true)
            .and_then(|(running, _)| running.native.ok_or(Error::Protection))
    } else {
        current.user_context()
    };
    let Ok(context) = context else {
        return fault(None);
    };
    // Only a trusted founder could have published the image variant. The
    // original Seat and Cage retain the exact authorized native addresses.
    let Some(mut ready) = (unsafe { user::prepare(image, context, funded) }) else {
        return fault(None);
    };
    let mut initial = program.initial;
    let mut yielding = Yield::Vacant(0);
    let mut pc = Some(image.entry as u64);
    loop {
        let observed = if funded {
            let Ok((running, context)) = funded_execution(current, true) else {
                return fault(pc);
            };
            match unsafe { ready.enter_funded(&running.local, running.occupancy) } {
                Some(FundedStep::Trap(frame)) => user::Step::Trap(frame),
                Some(FundedStep::Interrupted { next, pc: captured }) => {
                    pc = Some(captured);
                    let Some(next) = next else {
                        return fault(pc);
                    };
                    // The native step retained the exact User frame and
                    // drained the original expiry before this physical Leave.
                    unsafe {
                        running
                            .local
                            .leave_funded_user_stop(running.occupancy, context)
                    };
                    ready = next;
                    continue;
                }
                None => terminal.reject(format_args!("FAIL original Fund User coverage")),
            }
        } else {
            let Ok(mut step) = current.user_step() else {
                return fault(pc);
            };
            step.initial = initial;
            let Ok(Some(observed)) = current.enter_user_step(step, || unsafe { ready.enter() })
            else {
                return fault(pc);
            };
            // A pending doorbell can return Recheck before any User
            // instruction. Keep the original dependency through that retry.
            if !matches!(observed, user::Step::Recheck(_)) {
                initial = None;
            }
            observed
        };
        let frame = match observed {
            user::Step::Trap(frame) => frame,
            user::Step::Recheck(next) => {
                // A preexisting doorbell was serviced without entering
                // User. Preserve the unchanged frame and recheck Room.
                ready = next;
                continue;
            }
            user::Step::Interrupted {
                next,
                pc: interrupted,
            } => {
                // The original hardware source is settled; the next step
                // still revalidates the current Unit/Room and native root.
                pc = Some(interrupted);
                let Some(next) = next else {
                    return fault(pc);
                };
                ready = next;
                continue;
            }
        };
        pc = Some(frame.pc());
        if let Some(report) = frame.page_fault() {
            // The original occupancy owns even this terminal fault, until
            // the real dispatcher receives its native Leave.
            let end = End::Faulted(ExecutionFault {
                instruction: Some(report.pc),
                cause: ExecutionCause::Page,
                reason: FaultReason::NoRecoveryPath,
            });
            if !funded
                && let Ok(running) = current.running()
                && running.check_leave().is_ok()
                && let Ok((context, source)) =
                    with_unit_room(current.units, current.room, |units, room| {
                        room.check_unfunded(running.occupancy)?;
                        let (binding, context) = units.live(current.id())?;
                        let source = binding.fault();
                        if !running.local.on_stack(units.stack_range(current.id())?) {
                            return Err(Error::Protection);
                        }
                        Ok((context, source))
                    })
            {
                if let Some(source) = source
                    && !matches!(
                        source.delivery(running.occupancy),
                        Ok(core::ops::ControlFlow::Continue(_))
                    )
                {
                    // This one prepaid attempt already owns a receipt. The
                    // regular End path settles it, not a second fault.
                    return end;
                }
                if let Some(next) = unsafe {
                    frame.depart_page_fault(
                        &running.local,
                        running.occupancy,
                        context,
                        source.is_some(),
                    )
                } {
                    ready = next;
                    continue;
                }
            }
            // A refused native departure is not a stopped fault. Use the
            // normal terminal path, preserving a Stop already selected.
            return end;
        }
        let Some((selector, words)) = frame.call() else {
            return fault(pc);
        };
        let reply = match decode(selector, words) {
            Err(DecodeError::Routed) => match program.route {
                Some(route) if !funded => route(current, selector, words),
                _ => reply(Err(Transport::Unsupported)),
            },
            Err(DecodeError::Unknown) => reply(Err(Transport::Unknown)),
            Err(DecodeError::Invalid) => reply(Err(Transport::Invalid)),
            Ok(Control::Exit(value)) if funded => return End::Returned { value },
            Ok(Control::Exit(value)) => match current.exit_user(value) {
                Ok(never) => match never {},
                Err(_) => return fault(pc),
            },
            Ok(Control::Yield(sequence)) => match yielding.publish(sequence) {
                Err(error) => reply(Err(error)),
                Ok(()) => {
                    if funded {
                        let Ok((running, _)) = funded_execution(current, false) else {
                            return fault(pc);
                        };
                        let Some(context) = running
                            .local
                            .record_metered_exit(running.occupancy, MeterExit::UserYielded)
                        else {
                            return fault(pc);
                        };
                        unsafe { running.local.leave(running.occupancy, context) };
                    } else if current.yield_now().is_err() {
                        return fault(pc);
                    }
                    reply(Ok(Phase::Done))
                }
            },
            Ok(Control::Poll(sequence) | Control::Wait(sequence)) => {
                reply(yielding.observe(sequence))
            }
            Ok(Control::Forget(sequence)) => reply(yielding.forget(sequence)),
        };
        let Some(next) = frame.reply(reply) else {
            return fault(pc);
        };
        ready = next;
    }
}
