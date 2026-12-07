//! The original closed Queue keeps responsibility for its head.
use super::Queue;
use crate::{
    basis::copy::{self, CloseProgress, CloseStep, QueueId},
    metal::sync::treaty::TurnMode,
};

impl<const N: usize> Queue<N> {
    /// Closed heads remain retirement work after joint cancellation and
    /// cannot be observed as readable or claimed again.
    pub fn advance_close(&self, id: QueueId, mode: TurnMode) -> Result<CloseProgress, copy::Error> {
        match self.advance_close_local(id, mode)? {
            CloseStep::Retired => Ok(CloseProgress::Retired),
            CloseStep::Pending => Ok(CloseProgress::Pending),
            CloseStep::Claim(request) => match self.recover(request, mode) {
                Ok(_) | Err(copy::Error::Gone) => Ok(CloseProgress::Pending),
                Err(error) => Err(error),
            },
        }
    }
}
