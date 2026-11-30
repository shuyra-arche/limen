//! Joint installation and return of the prepaid Cage extension.

use core::ptr;

use crate::metal::memory::allocator::treaty::pool::{self, Pool};

use super::{
    CageOwner, CageRef, CloseProgress, Error, Phase, SUPPLIED_BINDINGS, SUPPLIED_HANDLES,
    SUPPLIED_RECEIVES, Tables, TurnMode, TurnWorkspace,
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
            pool.reserve_held(held, &reference.storage.state, |state| &mut state.preparing)
                .map_err(Error::Pool)?;
            let original = reference
                .locked(held)?
                .preparing
                .take()
                .expect("original allocation");
            let prepared = original.initialize(segment);
            assert!(
                prepared
                    .publish_held(held, &reference.storage.state, |state| &mut state.supplied)
                    .is_ok()
            );
            Ok(())
        })?
    }
}

impl CageRef {
    pub(super) fn return_segment(
        self,
        pool: &'static Pool<'static, Segment>,
        mode: TurnMode,
    ) -> Result<CloseProgress, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        plan.acquire(mode, |held| {
            let original = self
                .locked(held)?
                .supplied
                .take()
                .expect("original segment");
            assert!(ptr::eq(original.pool(), pool));
            if let Err((original, error)) = original.release_trivial_held(held) {
                self.locked(held)?.supplied = Some(original);
                return Err(Error::Pool(error));
            }
            self.locked(held)?.phase = Phase::Vacant;
            Ok(CloseProgress::Retired)
        })?
    }
}
