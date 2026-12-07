//! Receive one original root together with its logical Context publication.
use super::{Custody, Material, native};
use crate::basis::{
    cell::table::CellPage,
    nest::{
        ContextId, ContextOperation, ContextPermit, ContextPublication, ContextRights, Error, Nest,
        NestId, NestLocator, NestManagement, Phase,
    },
    pend::{BranchRevoker, HOLDING_PINS, HOLDING_TURNS, HoldingAccess},
};
use crate::cross::mapping::{context::RootObservation, effect::EffectStorage, internal};
use crate::metal::{
    identity::treaty::Slot,
    memory::mmu::external::table::{Format, Root},
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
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
    initial: ContextPublication,
    rights: ContextRights,
    mode: TurnMode,
) -> Result<(Custody, HoldingAccess<ContextPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
where
    native::Tree<CellPage>: From<Root<CellPage, F>>,
{
    attach_original::<F, { 5 + HOLDING_TURNS }, HOLDING_PINS>(
        nest,
        root,
        initial,
        rights,
        mode,
        |plan| management.plan(plan).map_err(Error::Pend),
        |held| {
            management
                .resolve_distribution(held)
                .map(|grant| grant.id())
                .map_err(Error::Pend)
        },
    )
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
    initial: ContextPublication,
    rights: ContextRights,
    mode: TurnMode,
) -> Result<(Custody, HoldingAccess<ContextPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
where
    native::Tree<CellPage>: From<Root<CellPage, F>>,
{
    let binding = owner.binding();
    attach_original::<F, 6, 0>(
        binding.owner(),
        root,
        initial,
        rights,
        mode,
        |plan| binding.owner().plan_origin(plan),
        |held| {
            let state = held.access(binding.state()).expect("original Nest");
            owner.check(state)?;
            if state.context_phase(owner.context())? != Phase::Open {
                return Err(Error::Shut);
            }
            Ok(owner.id())
        },
    )
}

/// Both actual authorities finish their checks before this one publication.
/// The callbacks cannot run after any receiver or native material changes.
fn attach_original<F: Format, const TURNS: usize, const PINS: usize>(
    nest: &'static Nest,
    root: Root<CellPage, F>,
    initial: ContextPublication,
    rights: ContextRights,
    mode: TurnMode,
    plan_authority: impl FnOnce(&mut TurnPlan<'_, '_>) -> Result<(), Error>,
    authorize: impl FnOnce(&mut TurnAccess<'_>) -> Result<NestId, Error>,
) -> Result<(Custody, HoldingAccess<ContextPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
where
    native::Tree<CellPage>: From<Root<CellPage, F>>,
{
    let inspect = ContextRights::new(&[ContextOperation::Inspect, ContextOperation::Shut])
        .expect("valid Context rights");
    let associate = ContextRights::new(&[
        ContextOperation::Inspect,
        ContextOperation::Shut,
        ContextOperation::Associate,
    ])
    .expect("valid Context rights");
    let project = ContextRights::new(&[
        ContextOperation::Inspect,
        ContextOperation::Shut,
        ContextOperation::Project,
        ContextOperation::Unproject,
        ContextOperation::Associate,
    ])
    .expect("valid Context rights");
    if rights != inspect && rights != associate && rights != project {
        return Err((root, Error::Scope));
    }
    let mut original = Some(root);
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
            // privilege in the Nest directory. Exact ContextId distinguishes it.
            let local = Slot::new(0).expect("one caller-owned custody position");
            let (permit, revoker) = initial.publish(nest, held, ContextPermit { id, rights })?;
            let material = Material {
                native: native::Custody::new(original.take().expect("unconsumed root").into()),
                effects: EffectStorage::new(),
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
    /// Read the original root together with its exact logical Context. A
    /// closed or not-yet-bound root remains observable until final return.
    pub fn observe_context(&self, context: ContextId) -> Result<RootObservation, Error> {
        if context != self.context() {
            return Err(Error::Scope);
        }
        self.locator().state().acquire(|state| {
            self.check(state)?;
            let phase = state.context_phase(context)?;
            Ok(RootObservation {
                phase,
                root: self.payload.native.root_id(),
            })
        })?
    }
}
