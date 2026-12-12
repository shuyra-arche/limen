//! First fixed-local User execution. The original Unit owns its control
//! sequence and uses the same Room and native destruction boundary.

use core::num::NonZeroU64;

use {
    limen_treaty::{
        control::{Control, DecodeError, decode},
        routing::{Identify, Kind, Selector},
    },
    metal::model::InternalAddress,
};

use crate::{
    basis::{
        room::Class,
        unit::{End, ExecutionCause, ExecutionFault, FaultReason, fault::FaultStep},
    },
    metal::processor::treaty::{
        self, Continuation, MeterExit, Terminal,
        user::{self, FundedStep, Image},
    },
};

use super::{Current, Error, ExecutionEntry, current::Running, with_unit_room};

const UNKNOWN: u64 = 1;
const INVALID: u64 = 2;
const BUSY: u64 = 5;
const EXPIRED: u64 = 7;
const ALREADY_PUBLISHED: u64 = 8;
const INVALID_SEQUENCE: u64 = 9;
const UNSUPPORTED: u64 = 12;
const DONE: u64 = 4 << 16;
const FORGOTTEN: u64 = 6 << 16;

struct Yield {
    watermark: u64,
    retained: bool,
}

impl Yield {
    fn next(&self, sequence: NonZeroU64) -> Result<(), u64> {
        if sequence.get() <= self.watermark {
            return Err(if sequence.get() == self.watermark && self.retained {
                ALREADY_PUBLISHED
            } else {
                EXPIRED
            });
        }
        if self.watermark.checked_add(1) != Some(sequence.get()) {
            return Err(INVALID_SEQUENCE);
        }
        if self.retained {
            return Err(BUSY);
        }
        Ok(())
    }

    fn result(&self, sequence: NonZeroU64) -> u64 {
        if sequence.get() > self.watermark {
            INVALID_SEQUENCE
        } else if sequence.get() != self.watermark || !self.retained {
            EXPIRED
        } else {
            DONE
        }
    }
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

pub(in crate::cross) fn run(current: &mut Current, image: Image, terminal: Terminal) -> End {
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
    let mut yielding = Yield {
        watermark: 0,
        retained: false,
    };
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
            let Ok(step) = current.user_step() else {
                return fault(pc);
            };
            let Ok(Some(observed)) = current.enter_user_step(step, || unsafe { ready.enter() })
            else {
                return fault(pc);
            };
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
                    && !source
                        .snapshot(current.id())
                        .is_ok_and(|state| matches!(state.step, FaultStep::Bound))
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
            Err(DecodeError::Routed) if funded => [UNSUPPORTED, 0, 0],
            Err(DecodeError::Routed) => routed(current, selector, words),
            decoded => [
                match decoded {
                    Ok(Control::Exit(value)) if funded => return End::Returned { value },
                    Ok(Control::Exit(value)) => match current.exit_user(value) {
                        Ok(never) => match never {},
                        Err(_) => return fault(pc),
                    },
                    Ok(Control::Yield(sequence)) => match yielding.next(sequence) {
                        Err(tag) => tag,
                        Ok(()) => {
                            // Advance and retain only this original request. Normal
                            // Room Yield supplies the next occupied continuation.
                            yielding.watermark = sequence.get();
                            yielding.retained = true;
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
                            DONE
                        }
                    },
                    Ok(Control::Poll(sequence) | Control::Wait(sequence)) => {
                        yielding.result(sequence)
                    }
                    Ok(Control::Forget(sequence)) => {
                        let result = yielding.result(sequence);
                        if result == DONE {
                            yielding.retained = false;
                            FORGOTTEN
                        } else {
                            result
                        }
                    }
                    Err(DecodeError::Unknown) => UNKNOWN,
                    Err(DecodeError::Invalid) => INVALID,
                    Err(DecodeError::Routed) => unreachable!("routed call"),
                },
                0,
                0,
            ],
        };
        let Some(next) = frame.reply(reply) else {
            return fault(pc);
        };
        ready = next;
    }
}

fn routed(current: &Current, word: u64, words: [u64; 6]) -> [u64; 3] {
    let selector = Selector::decode(word).expect("classified selector");
    if selector.kind() == Kind::Recall && words[2] == 2 {
        return match Identify::capture(selector, words) {
            Ok(request) => crate::cross::service::identify::reply(current, request),
            Err(_) => [INVALID, 0, 0],
        };
    }
    crate::cross::service::call::reply(current, selector, words)
}
