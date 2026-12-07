//! One owner for unpublished Unit, Cage and Context material. Immediate and
//! recoverable construction use the same publication and return rules.

use super::{Error, UnitPool};
use crate::{
    basis::{
        cage::{self, CageOwner, PreparedCage},
        nest::{ContextRef, PreparedExecution},
        unit::{ExecutionMemory, Origin, UnitId, UnitReservation},
    },
    cross::{execution::KernelBinding, mapping::internal::Binding},
    metal::sync::treaty::TurnAccess,
};

#[must_use]
pub(super) struct Materials {
    pub unit: UnitReservation,
    cage: Option<PreparedCage>,
    memory: Option<PreparedExecution>,
}

impl Materials {
    /// The caller has reserved the Unit and selected the Cage preparation's
    /// lifetime: one uninterrupted Turn or a retained constructor request.
    /// Every rejection returns all material under the same owner protection.
    pub(super) fn prepare(
        held: &mut TurnAccess<'_>,
        units: &UnitPool,
        unit: UnitReservation,
        cage: Result<Option<PreparedCage>, cage::Error>,
        memory: Option<Binding>,
    ) -> Result<Self, Error> {
        let cage = match cage {
            Ok(cage) => cage,
            Err(error) => {
                held.access(&units.state)
                    .expect("Unit owner")
                    .cancel_reserved(unit);
                return Err(error.into());
            }
        };
        let mut materials = Self {
            unit,
            cage,
            memory: None,
        };
        match memory
            .map(|native| {
                held.access(native.logical.state())
                    .expect("Nest owner")
                    .prepare_execution(native.logical, materials.unit.id)
            })
            .transpose()
        {
            Ok(prepared) => materials.memory = prepared,
            Err(error) => {
                materials.cancel(held, units, None);
                return Err(error.into());
            }
        }
        Ok(materials)
    }

    /// The last fallible resource operation borrows the preparation. A rejected
    /// binding leaves all material with its immediate or recoverable owner.
    pub(super) fn bind_cage(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<crate::basis::cage::CageBinding>, Error> {
        self.cage
            .as_ref()
            .map(|cage| cage.bind(held))
            .transpose()
            .map_err(Error::from)
    }

    /// All authority, origins and native projections were revalidated and the
    /// original Cage was bound in this joint Turn. Consume the preparation to
    /// publish Context membership and the Unit without another fallible step.
    pub(super) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        units: &UnitPool,
        mut binding: KernelBinding,
        memory: Option<Binding>,
        origin: Origin,
    ) -> (UnitId, Option<CageOwner>) {
        if let Some(prepared) = self.memory {
            let native = memory.expect("original Context");
            let reference = held
                .access(native.logical.state())
                .expect("Nest owner")
                .publish_execution(prepared);
            binding.memory = ExecutionMemory::Context { reference, native };
        }
        let unit = held
            .access(&units.state)
            .expect("Unit owner")
            .commit_reserved(self.unit, binding, origin);
        let fresh_cage = self.cage.and_then(|cage| cage.publish(held));
        (unit, fresh_cage)
    }

    pub(super) fn cancel(
        self,
        held: &mut TurnAccess<'_>,
        units: &UnitPool,
        memory: Option<ContextRef>,
    ) {
        if let Some(prepared) = self.memory {
            held.access(memory.expect("original Context").state())
                .expect("Nest owner")
                .cancel_execution(prepared);
        }
        if let Some(cage) = self.cage {
            cage.cancel(held);
        }
        held.access(&units.state)
            .expect("Unit owner")
            .cancel_reserved(self.unit);
    }
}
