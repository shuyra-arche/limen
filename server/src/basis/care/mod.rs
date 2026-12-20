//! The receiver owns the actual one- or two-sided maintenance operation.
//! Placement supplies the original position and controller. Physical
//! admission supplies the exact working mapping and access registration.
mod copy;
mod receiver;
mod zero;

use crate::basis::{
    hold::{FlatPermit, HeldAt},
    material::{CellPermit, care::usage::AccessSpec, grip},
    pend::HoldingAccess,
};
use metal::model::ByteRange;

pub use crate::basis::hold::maintenance::{
    CareControl, CareReceipt, CareRequest, CareRequestId, CareRequestState, CareResult,
};
pub use crate::basis::material::care::{CareId, CareMode, CareObservation, CarePhase};
pub use copy::CareCopy;
#[cfg(test)]
pub(crate) use copy::while_copy_executing;
pub use receiver::{CareOutcome, CareReceiver};
pub use zero::CareZero;

/// An exact held boundary and independently authorized byte range.
#[derive(Clone, Copy)]
pub struct CareSlice<C = HoldingAccess<FlatPermit>> {
    pub held: HeldAt,
    pub round: CareId,
    pub after: Option<grip::Id>,
    pub control: C,
    pub authority: HoldingAccess<CellPermit>,
    pub range: ByteRange,
}

impl<C: Into<CareControl>> CareSlice<C> {
    fn observe_control(self) -> (receiver::Side, CareControl) {
        let control = self.control.into();
        let physical = AccessSpec {
            round: self.round,
            control: control.identity(),
            authority: self.authority,
            range: self.range,
        };
        (
            receiver::Side {
                slot: self.held,
                physical,
            },
            control,
        )
    }
}
