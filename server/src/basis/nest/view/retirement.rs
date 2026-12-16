//! Sole logical settlement of an original view and its physical access obligations.
use super::{View, ViewId, ViewPhase, ViewProgress};
use crate::{
    basis::{
        cell::{self, Rights},
        nest::{
            DeckPermit, Error, MemoRetired, NestLocator, NestStorage, ProtectOutcome, ViewRetired,
            ViewRetirement,
        },
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::{
        identity::treaty::Slot,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::ptr;
use {limen_treaty::model::NestRange, metal::model::PhysicalRange};

impl NestLocator<'static> {
    pub(crate) fn settle_view(
        self,
        id: ViewId,
        range: NestRange,
        effect: Option<Slot>,
        physical: PhysicalRange,
        rights: Rights,
        mode: TurnMode,
    ) -> Result<ViewProgress, Error> {
        self.complete_view_removal(id, range, mode, |view, cell| {
            if view.effect_slot() != effect {
                return Err(Error::State);
            }
            view.current
                .access
                .finish_locked(
                    cell,
                    id.consumer(),
                    physical,
                    rights,
                    view.target().and_then(|target| target.replacement()),
                )
                .map_err(Error::Cell)
        })
    }
    fn complete_view_removal(
        self,
        id: ViewId,
        range: NestRange,
        mode: TurnMode,
        finish: impl FnOnce(&View, &mut cell::CellTurn<'_>) -> Result<(), Error>,
    ) -> Result<ViewProgress, Error> {
        let binding = self;
        let memo_id = id.memo();
        let (slot, retirement, view_retirement, protect_result, grants) =
            binding.state().acquire(|state| {
                let retirement = state.address.memos.original(memo_id)?.retirement;
                let view = state.refresh_view(id)?.view;
                Ok::<_, Error>((
                    view.current.access.slot(),
                    retirement,
                    view.retirement,
                    view.protect_completion(id),
                    state.view_grants(id)?,
                ))
            })??;
        let mut workspace = TurnWorkspace::<13>::new();
        let mut pins = [const { None }; 4];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        if let Some(receiver) = retirement {
            receiver.plan(&mut plan);
        }
        if let Some(receiver) = view_retirement {
            receiver.plan(&mut plan);
        }
        if let Some((_, receiver)) = protect_result {
            receiver.plan(&mut plan);
        }
        for grant in grants.into_iter().flatten() {
            grant.plan_retirement(&mut plan).map_err(Error::Pend)?;
        }
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            let memo = state.address.memos.original(memo_id)?;
            if memo.retirement.map(ptr::from_ref) != retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            let last = memo.views.counts().1 == 1;
            if state.view_grants(id)? != grants {
                return Err(Error::Busy);
            }
            let custody = state.custody_position(id.deck())?;
            let edit = state.refresh_view(id)?;
            if custody != Some(edit.view.effect_position().custody)
                || edit.view.effect_position().view != id
            {
                return Err(Error::Scope);
            }
            if edit.view.phase() != ViewPhase::Removing || edit.range != range {
                return Err(Error::State);
            }
            if edit.view.retirement.map(ptr::from_ref) != view_retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            let key = |(ticket, receiver)| (ticket, ptr::from_ref(receiver));
            if edit.view.protect_completion(id).map(key) != protect_result.map(key) {
                return Err(Error::Busy);
            }
            let memo_receipt = MemoRetired {
                memo: memo_id,
                placement: edit.placement,
                range,
            };
            let snapshot = edit.view.observation(edit.placement, range);
            if last && let Some(receiver) = retirement {
                receiver.pending(held, memo_id)?;
            }
            let view_receipt = view_retirement
                .map(|receiver| {
                    Ok::<_, Error>(ViewRetired {
                        view: id,
                        observed_revision: receiver.pending(held, id)?,
                        revision: snapshot.revision,
                        target_revision: snapshot.target.map(|(revision, _)| revision),
                        access: snapshot.access,
                        target_access: snapshot.target_access,
                    })
                })
                .transpose()?;
            for grant in grants.into_iter().flatten() {
                if !grant.registered(held).map_err(Error::Pend)? {
                    return Err(Error::State);
                }
            }
            let (state, mut cell) = slot.together(held, binding.state());
            let edit = state.refresh_view(id)?;
            finish(edit.view, &mut cell)?;
            // Keep the original accepted registrations until their edges settle.
            for grant in grants.into_iter().flatten() {
                grant.unregister(held).expect("original View registration");
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.unlink_view(id);
            if last {
                state.recovery.settle_memo_origin(memo_id);
                state.address.memos.settle(memo_id);
            }
            if let Some((ticket, receiver)) = protect_result {
                receiver.complete(held, ticket, ProtectOutcome::Withdrawn(ticket));
            }
            if let Some((receiver, receipt)) = view_retirement.zip(view_receipt) {
                receiver.complete(held, id, receipt);
            }
            if last && let Some(receiver) = retirement {
                receiver.complete(held, memo_id, memo_receipt);
            }
            Ok(ViewProgress::Removed)
        })?
    }
}

impl NestStorage {
    /// Withdraw the original view at its committed revision. The
    /// original receiver survives its initiating holder and subsequent reuse.
    pub fn unproject_observed(
        &self,
        id: ViewId,
        revision: u64,
        permit: HoldingAccess<DeckPermit>,
        receipt: &'static ViewRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("Nest owner");
        receipt.plan(&mut plan);
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.deck())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            let view = state.refresh_view(id)?.view;
            if view.current.revision != revision {
                return Err(Error::State);
            }
            if view
                .retirement
                .is_some_and(|original| !ptr::eq(original, receipt))
            {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, revision)?;
            let mut edit = held.access(&self.state).expect("Nest").refresh_view(id)?;
            edit.view.retirement = Some(receipt);
            edit.remove();
            Ok(())
        })?
    }

    /// Observe one original view independently of its siblings and Memo.
    pub fn observe_view_retirement(
        &'static self,
        id: ViewId,
        revision: u64,
        receiver: &'static ViewRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.memo().nest());
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(binding.state()).expect("original Nest");
            state.nest(binding.id())?;
            let view = state.refresh_view(id)?.view;
            if view.revision() != revision {
                return Err(Error::Scope);
            }
            if view
                .retirement
                .is_some_and(|original| !ptr::eq(original, receiver))
            {
                return Err(Error::Busy);
            }
            receiver.attach(held, id, revision)?;
            held.access(binding.state())
                .expect("original Nest")
                .refresh_view(id)
                .expect("validated original View")
                .view
                .retirement = Some(receiver);
            Ok(())
        })?
    }
}
