//! Two independently authorized and physically disjoint maintenance sides.

use super::{
    CareControl, CareOutcome, CareReceiver, CareSlice,
    receiver::{Receiver, Side},
};
use crate::basis::hold::{Error, Flat};
use crate::{
    basis::{
        care::CareId,
        material::{CellLocator, Rights, grip},
        pend::{HOLDING_PINS, HOLDING_TURNS},
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

#[cfg(test)]
#[path = "../../../tests/basis/care/copy.rs"]
mod tests;
#[cfg(test)]
pub(crate) use tests::while_copy_executing;

/// A permanent ordered [source, destination] receiver and its exact history.
pub type CareCopy = Receiver<2>;

impl CareCopy {
    /// Select this exact receiver and maintenance round as the byte audience.
    pub fn access_request(&'static self, round: CareId, rights: Rights) -> grip::Spec {
        grip::Spec::for_maintenance(round, CareReceiver::Copy(self).id(), rights)
    }

    pub fn observe(&self) -> Result<Option<[grip::Id; 2]>, Error> {
        self.active_ids()
    }

    pub fn original_pair(&self, side: grip::Id) -> Result<[grip::Id; 2], Error> {
        self.original_operation(side)
    }

    pub fn receipt(&self, accesses: [grip::Id; 2]) -> Result<Option<CareOutcome>, Error> {
        self.outcome(accesses)
    }

    pub fn acknowledge(&self, accesses: [grip::Id; 2]) -> Result<(), Error> {
        self.forget(accesses)
    }

    /// Copy the exact accepted spans outside all ordinary Turns.
    ///
    /// # Safety
    /// Preserve the admitted coherent-RAM mappings and exclude all
    /// conflicting access to either non-aliasing extent.
    pub unsafe fn copy(&'static self, accesses: [grip::Id; 2]) -> Result<(), Error> {
        unsafe {
            self.run_copy(
                accesses,
                #[cfg(test)]
                || {},
            )
        }
    }

    /// Protect the two real Flat/Slot and Cell positions and both
    /// independently held physical grants for admission. A same-Flat
    /// operation uses the same actual Turn only once.
    fn with_copy<R>(
        &'static self,
        flat: &Flat,
        destination: &Flat,
        sides: &[Side; 2],
        controls: &[CareControl; 2],
        mode: TurnMode,
        apply: impl FnOnce(&mut TurnAccess<'_>, [CellLocator; 2]) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let [read, write] = sides;
        let source = flat.prepare_slot(read.slot)?;
        let target = destination.prepare_slot(write.slot)?;
        let first = source.reference();
        let second = target.reference();
        if first.id() == second.id() || first.physical().overlaps(second.physical()) {
            return Err(Error::Scope);
        }
        // Both logical and both physical holding paths can be disjoint.
        let mut workspace = TurnWorkspace::<{ 5 + 4 * HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 4 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        source.plan(&mut plan);
        target.plan(&mut plan);
        self.plan(&mut plan);
        for side in sides {
            side.physical
                .authority
                .plan(&mut plan)
                .map_err(crate::basis::material::Error::from)?;
        }
        for control in controls {
            control.plan(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            let cells = [source.cell(held)?, target.cell(held)?];
            flat.check_maintenance_access_locked(held, read.slot, controls[0])?;
            destination.check_maintenance_access_locked(held, write.slot, controls[1])?;
            apply(held, cells)
        })?
    }

    /// Prepare one Read/Write copy between two exact, separately
    /// quiescent maintained Cells. Neither side is published on rejection.
    pub fn prepare(
        &'static self,
        flat: &Flat,
        read: CareSlice<impl Into<CareControl>>,
        destination: &Flat,
        write: CareSlice<impl Into<CareControl>>,
        mode: TurnMode,
    ) -> Result<[grip::Id; 2], Error> {
        let after = [read.after, write.after];
        let (read, read_control) = read.observe_control();
        let (write, write_control) = write.observe_control();
        let sides = [read, write];
        self.with_copy(
            flat,
            destination,
            &sides,
            &[read_control, write_control],
            mode,
            |held, cells| self.prepare_held(held, [flat, destination], &sides, after, cells),
        )
    }

    /// Revalidate both actual physical grants and preparations before
    /// transferring either original working mapping into the receiver.
    pub fn accept(
        &'static self,
        flat: &Flat,
        destination: &Flat,
        accesses: [grip::Id; 2],
        controls: [impl Into<CareControl>; 2],
        mode: TurnMode,
    ) -> Result<(), Error> {
        let controls = controls.map(Into::into);
        let sides = self.original_sides(accesses, &controls)?;
        self.with_copy(flat, destination, &sides, &controls, mode, |held, cells| {
            self.accept_held(held, cells, accesses)
        })
    }

    pub fn cancel(
        &'static self,
        flat: &Flat,
        destination: &Flat,
        accesses: [grip::Id; 2],
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_copy(flat, destination, accesses, CareOutcome::Cancelled, mode)
    }

    /// Settle both original accepted uses after actual copy completion.
    /// Their independent next synchronization boundaries are retained in
    /// the respective Cells, even after ordinary Flat or grant closure.
    pub fn finish(
        &'static self,
        flat: &Flat,
        destination: &Flat,
        accesses: [grip::Id; 2],
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle_copy(flat, destination, accesses, CareOutcome::Completed, mode)
    }

    fn settle_copy(
        &'static self,
        flat: &Flat,
        destination: &Flat,
        accesses: [grip::Id; 2],
        outcome: CareOutcome,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.settle::<9>(accesses, outcome, mode, |sides| {
            [flat.id(), destination.id()] == sides.map(|side| side.slot.flat())
        })
    }
}
