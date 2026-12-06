//! Joint installation and return of the prepaid Cage extension.

use core::ptr;

use crate::metal::memory::allocator::treaty::pool::{self, Pool};

use super::{
    CageLocator, CageOwner, CloseProgress, Error, Phase, ReceiveState, SUPPLIED_BINDINGS,
    SUPPLIED_HANDLES, SUPPLIED_RECEIVES, Tables, TurnMode, TurnWorkspace,
};

/// A bounded set of additional identity positions. One such segment may
/// be supplied to each Cage generation from its original typed Pool.
pub struct Segment(pub(super) Tables<SUPPLIED_HANDLES, SUPPLIED_RECEIVES, SUPPLIED_BINDINGS>);

const _: () = assert!(core::mem::size_of::<Segment>() <= pool::VALUE_BYTES);

impl CageOwner {
    /// Publish additional Handle, Receive and Binding positions from an
    /// already funded typed Pool. Ordinary reservations never grow the Cage.
    pub fn supply(
        &self,
        pool: &'static Pool<'static, Segment>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let reference = self.0;
        let segment = Segment(Tables::EMPTY);
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        reference.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = reference.locked(held)?;
            state.check_open()?;
            if state.supplied.is_some() {
                return Err(Error::Capacity);
            }
            pool.occupy_held(
                held,
                &reference.storage.state,
                |state| &mut state.supplied,
                segment,
            )
            .map_err(|(_, error)| Error::Pool(error))
        })?
    }
}

impl CageLocator {
    pub(super) fn return_segment(
        self,
        pool: &'static Pool<'static, Segment>,
        mode: TurnMode,
    ) -> Result<CloseProgress, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        let segment = plan.acquire(mode, |held| {
            let state = self.locked(held)?;
            if state.phase != Phase::Shutting {
                return Err(Error::NotShutting);
            }
            let original = state.supplied.as_ref().ok_or(Error::Gone)?;
            if !ptr::eq(original.pool(), pool) {
                return Err(Error::Gone);
            }
            // A Segment now owns linear holding references. Return it only
            // after its actual positions have settled, never by skipping Drop.
            let segment = &original.get().0;
            if segment.handles.iter().any(|slot| !slot.is_vacant())
                || segment
                    .receives
                    .iter()
                    .any(|slot| !matches!(slot.state, ReceiveState::Vacant))
                || segment.binding_slots.iter().any(|slot| slot.is_bound())
            {
                return Err(Error::References);
            }
            let original = state.supplied.take().expect("validated original segment");
            let segment = match original.take_held(held) {
                Ok(segment) => segment,
                Err((original, error)) => {
                    self.locked(held)?.supplied = Some(original);
                    return Err(Error::Pool(error));
                }
            };
            self.locked(held)?.phase = Phase::Vacant;
            Ok(segment)
        })??;
        drop(segment);
        Ok(CloseProgress::Retired)
    }
}
