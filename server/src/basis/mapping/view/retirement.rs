//! Sole logical settlement of an original view and its physical access obligations.
use super::{ViewId, ViewPhase, ViewProgress};
use crate::{
    basis::{
        mapping::{
            DeckPermit, Error, MemoRetired, NestLocator, NestStorage, ProtectOutcome, ViewRetired,
            ViewRetirement,
        },
        material::{Rights, grip},
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
    },
    utils::{
        identity::treaty::Slot,
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};
use core::ptr;
use {limen_treaty::model::NestRange, metal::model::PhysicalRange};

impl NestStorage {
    /// Close this exact view while its committed revision still matches.
    /// An accepted Protect keeps both accesses until native retirement completes.
    pub fn unproject(&self, id: ViewId, revision: u64) -> Result<(), Error> {
        self.state.acquire(|state| {
            state.nest(id.memo().nest())?;
            state.close_revision(id, revision)
        })?
    }

    /// Join the address owner with the additional Deck's Unproject holding
    /// to close the committed revision. Retirement survives the pier
    /// and keeps both sides of an in-flight protection until native withdrawal.
    pub fn unproject_authorized(
        &'static self,
        id: ViewId,
        revision: u64,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let binding = NestLocator::new(self, id.memo().nest());
        let mut space = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(binding.state()).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.deck())
            {
                return Err(Error::Scope);
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.nest(binding.id())?;
            state.close_revision(id, revision)
        })?
    }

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
            if view.revision != revision {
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

impl NestLocator<'static> {
    /// Accept one discovered use of an exactly closed Cell into the same
    /// monotonic Memo retirement as Unmap for the sole view. An in-flight Protect may
    /// have two uses, both of which remain owned until native settlement.
    /// This is a trusted discovery handoff, not ordinary DELETE authority.
    pub fn accept_closed_access(
        self,
        cursor: &mut grip::Scan,
        consumer: grip::Consumer,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let nest = self.id();
        if !ViewId::accepts_target(nest, consumer) {
            return Err(Error::Scope);
        }
        let binding = self;
        let slot = cursor.slot();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (state, mut cell) = slot.together(held, binding.state());
            state.nest(binding.id())?;
            if cursor
                .check_consumer(&mut cell, consumer, access)
                .map_err(Error::Cell)?
            {
                // A live Cell registration requires its original Memo.
                // Its absence cannot certify completion.
                let view = state
                    .view_target(binding.id(), consumer)
                    .ok_or(Error::Scope)?;
                let mut original = state.refresh_view(view).map_err(|_| Error::State)?;
                let owns = |original: &grip::Access| {
                    original.id() == access && ptr::eq(original.slot(), slot)
                };
                if !owns(&original.view.access) && !original.view.replacement().is_some_and(owns) {
                    return Err(Error::State);
                }
                original.remove();
            }
            // The exact owner has accepted retirement or the original
            // record has gone. Only now may the discovery pass advance.
            cursor.acknowledge(&mut cell, access);
            Ok(())
        })?
    }
}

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
        let memo_id = id.memo();
        let (slot, retirement, view_retirement, protect_result, grants) =
            self.state().acquire(|state| {
                let retirement = state.memo(memo_id)?.retirement;
                let view = state.refresh_view(id)?.view;
                Ok::<_, Error>((
                    view.access.slot(),
                    retirement,
                    view.retirement,
                    view.protect_completion(id),
                    state.view_grants(id)?,
                ))
            })??;
        let mut workspace = TurnWorkspace::<13>::new();
        let mut pins = [const { None }; 4];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(self.state()).expect("original Nest");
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
            let state = held.access(self.state()).expect("original Nest");
            let memo = state.memo(memo_id)?;
            if memo.retirement.map(ptr::from_ref) != retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            let last = memo.views.len() == 1;
            if state.view_grants(id)? != grants {
                return Err(Error::Busy);
            }
            state.custody_position(id.deck())?.ok_or(Error::Scope)?;
            let edit = state.refresh_view(id)?;
            if edit.view.phase() != ViewPhase::Removing || edit.range() != range {
                return Err(Error::State);
            }
            if edit.view.retirement.map(ptr::from_ref) != view_retirement.map(ptr::from_ref) {
                return Err(Error::Busy);
            }
            edit.view.check_completion(id, protect_result)?;
            let memo_receipt = MemoRetired {
                memo: memo_id,
                placement: edit.placement(),
                range,
            };
            // Admission checked the exact Cell generation and successor.
            // Removing freezes the original revision and its one target.
            let revision = edit.view.revision;
            let access = edit.view.access.id();
            let withdrawn = edit
                .view
                .stage
                .target()
                .map(|target| target.position(access).map(|(_, key)| key));
            if last && let Some(receiver) = retirement {
                receiver.pending(held, memo_id)?;
            }
            let view_receipt = view_retirement
                .map(|receiver| {
                    Ok::<_, Error>(ViewRetired {
                        view: id,
                        observed_revision: receiver.pending(held, id)?,
                        revision,
                        access,
                        withdrawn,
                    })
                })
                .transpose()?;
            for grant in grants.into_iter().flatten() {
                if grant
                    .retirement_target(held)
                    .map_err(Error::Pend)?
                    .is_none()
                {
                    return Err(Error::State);
                }
            }
            let (state, mut cell) = slot.together(held, self.state());
            let edit = state.refresh_view(id)?;
            let view = edit.view;
            if view.effect_slot() != effect {
                return Err(Error::State);
            }
            // Withdrawal must validate both revisions before unlinking either one.
            if let Some(replacement) = view.replacement() {
                let permitted = view
                    .access
                    .check_replacement(&mut cell, id.consumer(), replacement, physical)
                    .map_err(Error::Cell)?;
                if !permitted.covers(rights) {
                    return Err(Error::Cell(crate::basis::material::Error::Scope));
                }
            } else {
                view.access
                    .check_finish(&mut cell, id.consumer(), physical, rights)
                    .map_err(Error::Cell)?;
            }
            let retired = held
                .access(self.state())
                .expect("original Nest")
                .unlink_view(id);
            let super::ViewStage::Removing(target) = retired.stage else {
                unreachable!("checked removal")
            };
            for grant in [retired.deck_grant, retired.span_grant]
                .into_iter()
                .flatten()
            {
                grant.release(held);
            }
            retired.access.finish(held);
            if let Some(access) = target.and_then(|t| t.into_replacement()) {
                access.finish(held);
            }
            if last {
                let state = held.access(self.state()).expect("original Nest");
                state.settle_memo(memo_id);
            }
            if let Some((ticket, receiver)) = protect_result {
                receiver.complete(held, ProtectOutcome::Withdrawn(ticket));
            }
            if let Some((receiver, receipt)) = view_retirement.zip(view_receipt) {
                receiver.complete(held, receipt);
            }
            if last && let Some(receiver) = retirement {
                receiver.complete(held, memo_receipt);
            }
            Ok(ViewProgress::Removed)
        })?
    }
}
