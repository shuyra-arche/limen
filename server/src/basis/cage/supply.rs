//! Joint installation and return of the prepaid Cage extension.

use core::ptr;

use crate::metal::memory::allocator::treaty::pool::{self, Occupied, Pool};

use super::{
    BINDINGS, CageLocator, CageOwner, CloseProgress, Error, HANDLES, RECEIVES, ReceiveState,
    SUPPLIED_BINDINGS, SUPPLIED_HANDLES, SUPPLIED_RECEIVES, TurnMode, TurnWorkspace,
    binding::BindingPosition,
    receive::{Audience, ReceivePosition},
    wire::WirePosition,
};

use crate::basis::pend::HoldingPosition;

pub(super) struct Tables<const H: usize, const R: usize, const B: usize> {
    pub(super) binding_slots: [BindingPosition; B],
    pub(super) handles: [HoldingPosition; H],
    pub(super) wire: [Option<WirePosition>; H],
    pub(super) receives: [ReceivePosition; R],
}

impl<const H: usize, const R: usize, const B: usize> Tables<H, R, B> {
    const EMPTY: Self = Self {
        binding_slots: [const { BindingPosition::Vacant(None) }; B],
        handles: [const { HoldingPosition::EMPTY }; H],
        wire: [None; H],
        receives: [const {
            ReceivePosition {
                generation: None,
                audience: Audience::Owner,
                state: ReceiveState::Vacant,
            }
        }; R],
    };
}

/// Keep the resident positions and actual extension together. Binding
/// accounting belongs to these positions, not to the namespace lifecycle.
pub(super) struct Positions {
    pub(super) bindings: usize,
    pub(super) resident: Tables<HANDLES, RECEIVES, BINDINGS>,
    pub(super) supplied: Option<Occupied<'static, 'static, Segment>>,
}

impl Positions {
    pub(super) const EMPTY: Self = Self {
        bindings: 0,
        resident: Tables::EMPTY,
        supplied: None,
    };
}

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
            if state.positions.supplied.is_some() {
                return Err(Error::Capacity);
            }
            pool.occupy_held(
                held,
                &reference.storage.state,
                |state| &mut state.positions.supplied,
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
            state.lifecycle.cursor()?;
            let original = state.positions.supplied.as_ref().ok_or(Error::Gone)?;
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
            let original = state
                .positions
                .supplied
                .take()
                .expect("validated original segment");
            let segment = match original.take_held(held) {
                Ok(segment) => segment,
                Err((original, error)) => {
                    self.locked(held)?.positions.supplied = Some(original);
                    return Err(Error::Pool(error));
                }
            };
            self.locked(held)?.lifecycle.retire();
            Ok(segment)
        })??;
        drop(segment);
        Ok(CloseProgress::Retired)
    }
}
