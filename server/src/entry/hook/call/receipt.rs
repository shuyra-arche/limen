//! Keep User output preparation outside the Turn. Only a second observation
//! with the original authority may park a still-pending Wait.
use super::{Output, Refusal, call_turn, entry_grant_cage, return_result};
use crate::{
    basis::unit::CallResult,
    cross::{
        continuation::{Current, Error as CurrentError},
        holding::HoldingSource,
    },
    units::request::{Grant, RecallWait, ReceiptReply},
};
use limen_treaty::routing::{Form, ReceiptAccess};

enum Stage {
    Probe,
    Commit(Result<(), Refusal>),
}

enum Reply {
    Immediate(CallResult),
    Prepare { body: bool },
    Parked(&'static metal::processor::treaty::Continuation),
}

#[inline(never)]
pub(super) fn reply(current: &Current, access: ReceiptAccess) -> Result<[u64; 3], Refusal> {
    let running = current.running()?;
    let call = running.occupancy;
    let cage = current.cage_source()?.ok_or(Refusal::Denied)?;
    let entry = cage.resolve_wire(access.receipt)?;
    let source = HoldingSource::<Grant>::from((cage, entry)).discover()?;
    let found = call_turn(
        current,
        &source,
        |_| Ok(()),
        |held| Ok(source.holding(held)?.resolve(held)?),
    )?;
    let buffer = access.form == Form::Buffer;
    let observe = |stage| {
        call_turn(
            current,
            &source,
            |plan| Ok(found.plan_receipt(plan)?),
            |held| {
                held.access(&current.room.state)
                    .ok_or(Refusal::Denied)?
                    .check_continuing(call)
                    .map_err(CurrentError::from)?;
                let holding = source.holding(held)?;
                let checked = holding.resolve(held)?;
                let (route, body) =
                    checked.receipt(held, call.unit().binding(), access.operation)?;
                if !body && access.output.is_some() {
                    return Err(Refusal::Invalid);
                }
                if let ReceiptReply::Immediate(result) = route.access_receipt(&access, body)? {
                    return Ok(Reply::Immediate(result));
                }
                match stage {
                    Stage::Probe => return Ok(Reply::Prepare { body }),
                    Stage::Commit(prepared) => prepared?,
                }
                let _ = route.reserve_observation(access.sequence)?;
                let cage = entry_grant_cage(current, held)?;
                let context = running.park_call(current, held)?;
                checked
                    .receipt(held, call.unit().binding(), access.operation)
                    .expect("authorized Receipt")
                    .0
                    .reserve_observation(access.sequence)
                    .expect("reserved observation")
                    .publish(RecallWait {
                        call,
                        cage,
                        entry,
                        holding,
                        buffer,
                    });
                Ok(Reply::Parked(context))
            },
        )
    };
    let prepare = || Output::prepare(current, access.output).map(Some);
    let (output, result) = match observe(Stage::Probe)? {
        Reply::Immediate(result) => {
            let output = match result {
                CallResult::Register(_) => Ok(None),
                CallResult::Buffer(_) => prepare(),
            };
            (output, result)
        }
        Reply::Prepare { body } => {
            let output = if buffer && body { prepare() } else { Ok(None) };
            running.check_leave()?;
            let prepared = output.as_ref().map(|_| ()).map_err(|error| *error);
            let result = match observe(Stage::Commit(prepared))? {
                Reply::Immediate(result) => result,
                // The joint Turn published the observer and its exact Park.
                Reply::Parked(context) => unsafe { running.leave_call(current, context) }?,
                Reply::Prepare { .. } => unreachable!("output already prepared"),
            };
            (output, result)
        }
        Reply::Parked(_) => unreachable!("probe cannot park"),
    };
    Ok(return_result(current, output, result))
}
