//! Receive and settlement under the original live Cage binding.
use super::{CageSource, SourceError};
use crate::{
    basis::cage::{Cancel, GrantModes, LocalHandle, LocalReceive},
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

impl CageSource<'_> {
    /// Reserve for this exact Unit binding alone. A copied receive token
    /// confers no observation authority on another binding or the owner.
    pub fn reserve_receive(self) -> Result<LocalReceive, SourceError> {
        self.reserve_grant(GrantModes::ALL)
    }

    pub fn reserve_grant(self, modes: GrantModes) -> Result<LocalReceive, SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().reserve_bound(held, binding, modes)?)
        })?
    }

    pub fn receive_result(self, receive: LocalReceive) -> Result<Option<LocalHandle>, SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().result_bound(held, binding, receive)?)
        })?
    }

    pub fn cancel_receive(self, receive: LocalReceive) -> Result<Cancel, SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().cancel_bound(held, binding, receive)?)
        })?
    }

    pub fn forget_receive(self, receive: LocalReceive) -> Result<(), SourceError> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            let binding = self.origin(held)?.ok_or(SourceError::Protection)?;
            Ok(self.reference().forget_bound(held, binding, receive)?)
        })?
    }
}
