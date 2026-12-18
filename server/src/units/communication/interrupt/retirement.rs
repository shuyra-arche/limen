//! One close transition for an authorized manager or either revoked edge.

use super::{BindingId, Error, InterruptSource, programming::Retirement};
use crate::{
    basis::pend::{Discovery, HOLDING_PINS, Registration, Sweep, role::RolePermit},
    cross::holding::{Admission, CAGE_AUTHORITY_TURNS, HoldingSource, SourceError},
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

enum Close {
    Manager(Admission<RolePermit>),
    Revoke(Registration),
}

impl<const N: usize> InterruptSource<N> {
    pub fn unbind<'a>(
        &'static self,
        control: impl Into<HoldingSource<'a, RolePermit>>,
        id: BindingId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.close(id, Close::Manager(control.into().discover()?), mode)
    }

    /// Try one bounded discovery step. Only an exact use of this source is
    /// acknowledged. Other candidates remain discoverable by their owners.
    pub fn advance_revocation(&'static self, sweep: &Sweep, mode: TurnMode) -> Result<bool, Error> {
        let Discovery::Use(key) = sweep.discover(mode).map_err(SourceError::from)? else {
            return Ok(false);
        };
        let Some(id) = self.state.acquire(|state| {
            let binding = state.state.as_ref()?;
            binding
                .keys()
                .contains(&key)
                .then(|| self.identity(state.generation.expect("issued binding")))
        })?
        else {
            return Ok(false);
        };
        self.close(id, Close::Revoke(key), mode)?;
        Ok(true)
    }

    fn close(&'static self, id: BindingId, cause: Close, mode: TurnMode) -> Result<(), Error> {
        let sender = self
            .state
            .acquire(|state| self.original(state, id).map(|binding| binding.sender))??;
        // Manager with optional Unit and Cage, role custody, source,
        // sending position and branch. Discovery only needs its own edge.
        let mut work = TurnWorkspace::<{ CAGE_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; HOLDING_PINS + 1];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("IRQ record");
        if let Some(sender) = sender {
            sender
                .holding
                .plan_release(&mut plan)
                .map_err(SourceError::from)?;
        }
        match &cause {
            Close::Manager(control) => {
                self.control.plan_role(&mut plan);
                control.plan_authority(&mut plan)?;
            }
            Close::Revoke(key) => key.plan_branch(&mut plan).map_err(SourceError::from)?,
        }
        plan.acquire(mode, |held| {
            let binding = self.original(held.access(&self.state).expect("IRQ record"), id)?;
            let keys = binding.keys();
            let handoff = match cause {
                Close::Manager(control) => {
                    let holding = control.holding(held)?;
                    self.control
                        .role_held(held, holding, Self::class())
                        .map_err(SourceError::from)?;
                    None
                }
                Close::Revoke(key) => {
                    if !keys.contains(&key) {
                        return Err(Error::Stale);
                    }
                    let Some(target) = key.handoff_target(held).map_err(SourceError::from)? else {
                        return Ok(());
                    };
                    if target != self.target(id.generation) {
                        return Err(Error::Stale);
                    }
                    Some(key)
                }
            };

            self.shut_held(held, id)?;
            if let Some(key) = handoff {
                key.acknowledge_handoff(held);
            }
            Ok(())
        })?
    }

    pub(super) fn shut_held(
        &self,
        held: &mut crate::utils::sync::treaty::TurnAccess<'_>,
        id: BindingId,
    ) -> Result<(), Error> {
        let current = self
            .original(held.access(&self.state).expect("IRQ record"), id)?
            .sender;
        if let Some(sender) = current {
            // A revoked grant must still be releasable. Both original
            // registrations remain owned by the same record throughout.
            sender
                .holding
                .release_locked(held)
                .map_err(SourceError::from)?;
            let state = held.access(&self.state).expect("IRQ record");
            let binding = state.state.as_mut().expect("same bound source Turn");
            binding.hardware.close();
            binding.sender = None;
        }

        Ok(())
    }

    pub fn retire_unprogrammed(&'static self, id: BindingId, mode: TurnMode) -> Result<(), Error> {
        self.finish(id, Retirement::Unprogrammed, mode)
    }

    pub fn finalize(&'static self, id: BindingId, mode: TurnMode) -> Result<(), Error> {
        self.finish(id, Retirement::Native, mode)
    }

    /// The owner releases the reserved history only after all dependent
    /// original results and observation borrows have been forgotten.
    pub fn forget_retired(&self, id: BindingId) -> Result<(), Error> {
        self.history.acquire(|history| {
            if history
                .as_ref()
                .is_none_or(|h| self.identity(h.generation) != id)
            {
                return Err(Error::Stale);
            }
            *history = None;
            Ok(())
        })?
    }

    fn finish(
        &'static self,
        id: BindingId,
        retirement: Retirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let keys = self.state.acquire(|state| {
            let binding = self.original(state, id)?;
            if binding.sender.is_some() {
                return Err(Error::Occupied);
            }
            Ok(binding.keys())
        })??;
        // Source, two branches and up to two distinct edge pools.
        let mut work = TurnWorkspace::<6>::new();
        let mut pins = [const { None }; 2];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("IRQ record");
        plan.insert(&self.history).expect("retained generation");
        for key in keys {
            key.plan_retirement(&mut plan).map_err(SourceError::from)?;
        }
        let retired = plan.acquire(mode, |held| {
            let original = self.original(held.access(&self.state).expect("IRQ record"), id)?;
            if original.sender.is_some() || original.keys() != keys {
                return Err(Error::Stale);
            }
            let hw = &original.hardware;
            if !hw.can_retire(retirement) {
                return Err(Error::Pending);
            }
            let history = super::programming::History {
                generation: id.generation,
                rows: hw.rows,
            };
            if held.access(&self.history).expect("history").is_some() {
                return Err(Error::Occupied);
            }
            for key in keys {
                if !key.registered(held).map_err(SourceError::from)? {
                    return Err(Error::Stale);
                }
            }
            for key in keys {
                key.unregister(held)
                    .expect("distinct checked registrations under the same Turn");
            }
            *held.access(&self.history).expect("history") = Some(history);
            Ok(held
                .access(&self.state)
                .expect("IRQ record")
                .state
                .take()
                .expect("original binding"))
        })??;
        drop(retired);
        Ok(())
    }
}
