//! Bounded independent discovery of old Queue obligations.
use super::{Error, Queue};
use crate::{
    basis::copy::{CloseProgress, QueueId},
    utils::sync::treaty::TurnMode,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceProgress {
    Open,
    Shutting,
    Retired,
}

impl<const N: usize> Queue<N> {
    /// Bounded progress for a resident queue, including one without waiters.
    /// The service owner retains the queue identity and repeats this step.
    /// No new caller or explicit Delete is needed to finish last-grant Shut.
    pub fn service(&self, id: QueueId, mode: TurnMode) -> Result<ServiceProgress, Error> {
        self.collect_grants(id, 1)?;
        if !self.is_shutting(id)? {
            self.advance_producer(id, mode)?;
            self.advance_claim(id, mode)?;
        }
        if self.is_shutting(id)? {
            Ok(match self.advance_close(id, mode)? {
                CloseProgress::Pending => ServiceProgress::Shutting,
                CloseProgress::Retired => ServiceProgress::Retired,
            })
        } else {
            Ok(ServiceProgress::Open)
        }
    }
}
