//! Receive one original root together with its logical Context publication.
use super::{Custody, Material, RequesterProvider, RootSlot, native};
use crate::basis::{
    cell::table::CellPage,
    nest::{
        DeckId, DeckOperation, DeckPermit, DeckPublication, DeckRights, Error, Nest, NestId,
        NestLocator, NestManagement, Phase,
    },
    pend::{BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
};
use crate::cross::custody::{RootObservation, effect::EffectStorage, internal};
use {
    crate::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::memory::mmu::external::table::{Format, Root},
};

/// Receive the idle original tree in this caller's exclusive custody. Its
/// first management holding and independent close duty publish together.
///
/// # Safety
/// The supplied tree is empty and exclusively owned. All earlier bindings,
/// commands and walks have settled. Keep this custody reachable until its
/// original native retirement and logical return have completed.
pub unsafe fn attach<F: Format>(
    nest: &'static Nest,
    management: HoldingAccess<NestManagement>,
    root: Root<CellPage, F>,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
where
    native::Tree<CellPage>: From<Root<CellPage, F>>,
{
    attach_managed(nest, management, root, initial, rights, mode, |root| {
        native::Custody::new(root.into())
    })
}

/// Receive an independent original tree under an actual trusted root owner.
/// Its existing custody authorizes creation in the same original Nest; the
/// newly supplied tree and its first grant retain their own lifetime.
///
/// # Safety
/// Meet `attach` for the supplied external tree and its independent owner.
pub unsafe fn attach_owned<F: Format>(
    owner: &internal::Custody<'_, '_>,
    root: Root<CellPage, F>,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
where
    native::Tree<CellPage>: From<Root<CellPage, F>>,
{
    attach_under_owner(owner, root, initial, rights, mode, |root| {
        native::Custody::new(root.into())
    })
}

type Supplied<C> = (
    Root<CellPage, <C as metal::memory::mmu::external::usage::TreeBinding>::Format>,
    &'static mut RootSlot<CellPage, C>,
);

/// Attach an original typed root and an exclusive Image-supplied slot.
/// Rejection returns both original inputs.
///
/// # Safety
/// Meet the original root and lifetime requirements of `attach`.
pub unsafe fn attach_provided<C: RequesterProvider>(
    nest: &'static Nest,
    management: HoldingAccess<NestManagement>,
    root: Root<CellPage, C::Format>,
    slot: &'static mut RootSlot<CellPage, C>,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (Supplied<C>, Error)> {
    attach_managed(
        nest,
        management,
        (root, slot),
        initial,
        rights,
        mode,
        |(root, slot)| native::Custody::provided(root, slot),
    )
}

/// Attach an original typed root and its Image-supplied slot under the
/// authority of an existing custody in the same original Nest.
///
/// # Safety
/// Meet the original root and lifetime requirements of `attach_owned`.
pub unsafe fn attach_owned_provided<C: RequesterProvider>(
    owner: &internal::Custody<'_, '_>,
    root: Root<CellPage, C::Format>,
    slot: &'static mut RootSlot<CellPage, C>,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (Supplied<C>, Error)> {
    attach_under_owner(
        owner,
        (root, slot),
        initial,
        rights,
        mode,
        |(root, slot)| native::Custody::provided(root, slot),
    )
}

fn attach_managed<S>(
    nest: &'static Nest,
    management: HoldingAccess<NestManagement>,
    source: S,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
    material: impl FnOnce(S) -> native::Custody<CellPage>,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (S, Error)> {
    attach_original::<S, { 5 + HOLDING_TURNS }, HOLDING_PINS>(
        nest,
        source,
        initial,
        rights,
        mode,
        material,
        |plan| management.plan(plan).map_err(Error::Pend),
        |held| {
            management
                .resolve_distribution(held)
                .map(|grant| grant.id())
                .map_err(Error::Pend)
        },
    )
}

fn attach_under_owner<S>(
    owner: &internal::Custody<'_, '_>,
    source: S,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
    material: impl FnOnce(S) -> native::Custody<CellPage>,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (S, Error)> {
    let binding = owner.binding();
    attach_original::<S, 6, 0>(
        binding.owner(),
        source,
        initial,
        rights,
        mode,
        material,
        |plan| binding.owner().plan_origin(plan),
        |held| {
            let state = held.access(binding.state()).expect("original Nest");
            owner.check(state)?;
            if state.deck_phase(owner.context())? != Phase::Living {
                return Err(Error::Shut);
            }
            Ok(owner.id())
        },
    )
}

/// Both actual authorities finish their checks before this one publication.
/// The callbacks cannot run after any receiver or native material changes.
fn attach_original<S, const TURNS: usize, const PINS: usize>(
    nest: &'static Nest,
    source: S,
    initial: DeckPublication,
    rights: DeckRights,
    mode: TurnMode,
    receive: impl FnOnce(S) -> native::Custody<CellPage>,
    plan_authority: impl FnOnce(&mut TurnPlan<'_, '_>) -> Result<(), Error>,
    authorize: impl FnOnce(&mut TurnAccess<'_>) -> Result<NestId, Error>,
) -> Result<(Custody, HoldingAccess<DeckPermit>, BranchRevoker), (S, Error)> {
    let inspect = DeckRights::new(&[DeckOperation::Inspect, DeckOperation::Shut])
        .expect("valid Context rights");
    let associate = DeckRights::new(&[
        DeckOperation::Inspect,
        DeckOperation::Shut,
        DeckOperation::Associate,
    ])
    .expect("valid Context rights");
    let project = DeckRights::new(&[
        DeckOperation::Inspect,
        DeckOperation::Shut,
        DeckOperation::Project,
        DeckOperation::Unproject,
        DeckOperation::Associate,
    ])
    .expect("valid Context rights");
    if rights != inspect && rights != associate && rights != project {
        return Err((source, Error::Scope));
    }
    let mut original = Some(source);
    let mut workspace = TurnWorkspace::<TURNS>::new();
    let mut pins = [const { None }; PINS];
    let mut plan = workspace.plan_with_pins(&mut pins);
    plan.insert(&nest.state).expect("original Nest");
    plan_authority(&mut plan)
        .map_err(|error| (original.take().expect("unconsumed root"), error))?;
    initial.plan(&mut plan);
    let result = plan
        .acquire(mode, |held| {
            let nest_id = authorize(held)?;
            let id = held
                .access(&nest.state)
                .expect("original Nest")
                .prepare_context(nest_id)?;
            // This value is the sole payload in this owner, not a first-Context
            // privilege in the Nest directory. Exact DeckId distinguishes it.
            let local = Slot::new(0).expect("one caller-owned custody position");
            let (permit, revoker) = initial.publish(nest, held, DeckPermit { id, rights })?;
            let material = Material {
                native: receive(original.take().expect("unconsumed root")),
                effects: EffectStorage::new(),
                retired: false,
            };
            held.access(&nest.state)
                .expect("original Nest")
                .publish_context(id, local);
            Ok((
                Custody::new(NestLocator::new(nest, id.nest()), id, local, material),
                permit,
                revoker,
            ))
        })
        .map_err(Error::from)
        .and_then(core::convert::identity);
    result.map_err(|error| (original.expect("rejected original root"), error))
}

impl Custody {
    /// Recover the original Image-supplied slot after native and logical return.
    /// Rejection preserves this exact custody and its current obligations.
    pub fn reclaim_root_slot<C: RequesterProvider>(
        self,
    ) -> Result<&'static mut RootSlot<CellPage, C>, Self> {
        if !self.payload.retired {
            return Err(self);
        }
        let super::super::Custody {
            locator,
            context,
            local,
            payload,
        } = self;
        let Material {
            native,
            effects,
            retired,
        } = payload;
        match native.reclaim_slot::<C>() {
            Ok(slot) => Ok(slot),
            Err(native) => Err(Self::new(
                locator,
                context,
                local,
                Material {
                    native,
                    effects,
                    retired,
                },
            )),
        }
    }

    /// Read the original root together with its exact logical Context. A
    /// closed or not-yet-bound root remains observable until final return.
    pub fn observe_deck(&self, context: DeckId) -> Result<RootObservation, Error> {
        if context != self.context() {
            return Err(Error::Scope);
        }
        self.locator().state().acquire(|state| {
            self.check(state)?;
            let phase = state.deck_phase(context)?;
            Ok(RootObservation {
                phase,
                root: self.payload.native.root_id(),
            })
        })?
    }
}
