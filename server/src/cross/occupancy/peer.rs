//! Exact ordinary execution through a published RV64 target peer.

use super::{Error, entry::Start, prepared};
use {
    crate::{
        basis::{
            cell::table::CellPage,
            room::{Occupancy, Room},
        },
        cross::{
            continuation::{UnitPool, with_unit_room},
            custody::internal::{Binding, Custody},
        },
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::{
        memory::mmu::{
            internal::{Peer, SharedInstallation, Usage},
            treaty::SwitchError,
        },
        processor::treaty::{DispatchSet, LocalExecution, Terminal, cooperative_ready_in},
    },
};

/// One admitted occupancy with the actual predecessor and exact target peer.
/// Retain it on the original dispatcher through a failed install or restore.
#[must_use]
pub struct PeerDispatch<'local, 'scope> {
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &'local DispatchSet<Occupancy>,
    local: LocalExecution<'static, Occupancy>,
    occupancy: Occupancy,
    target: Binding,
    peer: &'static Peer,
    installation: SharedInstallation<'static, 'local, 'scope>,
}

/// Hold the original Unit and claim its exact already published target peer
/// while still on the predecessor. This command issues no native write.
///
/// # Safety
/// Own the original dispatcher and all live mappings shared by both roots.
/// Keep this duty with that dispatcher until restore and release complete.
/// Retain the original trees, pending native writes, and unresolved effects
/// on failure; an error from install is not an unused occupancy.
pub unsafe fn prepare<'local, 'scope>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &'local DispatchSet<Occupancy>,
    kernel: &'local mut Usage<'_, 'scope, CellPage>,
    peer: &'static Peer,
) -> Result<Option<PeerDispatch<'local, 'scope>>, Error> {
    unsafe { prepare_over(units, room, dispatchers, Predecessor::Usage(kernel), peer) }
}

/// Prepare the ordinary Unit while retaining its independently published
/// predecessor. The original home binding is checked before claiming T.
///
/// # Safety
/// The same native continuity, dispatcher ownership, and recovery
/// requirements as [prepare] apply.
pub unsafe fn prepare_owned<'local, 'scope>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &'local DispatchSet<Occupancy>,
    kernel: &'local mut Custody<'_, 'scope>,
    home: Binding,
    peer: &'static Peer,
) -> Result<Option<PeerDispatch<'local, 'scope>>, Error> {
    unsafe {
        prepare_over(
            units,
            room,
            dispatchers,
            Predecessor::Owned(kernel, home),
            peer,
        )
    }
}

enum Predecessor<'local, 'control, 'scope> {
    Usage(&'local mut Usage<'control, 'scope, CellPage>),
    Owned(&'local mut Custody<'control, 'scope>, Binding),
}

unsafe fn prepare_over<'local, 'scope>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &'local DispatchSet<Occupancy>,
    kernel: Predecessor<'local, '_, 'scope>,
    peer: &'static Peer,
) -> Result<Option<PeerDispatch<'local, 'scope>>, Error> {
    let (processor, local) = prepared::dispatcher(units, room, dispatchers)?;
    if !local.can_prepare() {
        return Err(Error::Busy);
    }
    let usage = match &kernel {
        Predecessor::Usage(usage) => &**usage,
        Predecessor::Owned(custody, _) => custody.installed_usage(),
    };
    let (_, predecessor) = usage.installed().ok_or(Error::Protection)?;
    // Check the actual dispatcher profile before any Turn supplies masking.
    if !cooperative_ready_in(Some(predecessor)) {
        return Err(Error::Unsupported);
    }
    let Some((candidate, target)) = with_unit_room(units, room, |units, room| {
        let Some(candidate) = room.nominate(processor)? else {
            return Ok::<_, Error>(None);
        };
        Ok(Some((
            candidate,
            prepared::source(units, candidate.unit())?,
        )))
    })?
    else {
        return Ok(None);
    };
    let mut workspace = TurnWorkspace::<8>::new();
    let mut plan = workspace.plan();
    plan.insert(&units.state).expect("original Unit");
    plan.insert(&room.state).expect("original Room");
    target.plan(&mut plan)?;
    if let Predecessor::Owned(_, home) = &kernel {
        home.plan(&mut plan)?;
    }
    let (occupancy, installation) = plan.acquire(TurnMode::Slow, |held| {
        if matches!(&kernel, Predecessor::Usage(_)) {
            target.check_peer(held, peer)?;
        }
        let (unit_records, room_state) = held
            .access_pair(&units.state, &room.state)
            .expect("original Unit and Room");
        room_state.check_preparation(candidate)?;
        prepared::original(unit_records, candidate.unit(), target)?;
        let installation = match kernel {
            Predecessor::Usage(usage) => {
                unsafe { peer.bind_over(usage) }.map_err(crate::basis::nest::Error::Switch)?
            }
            Predecessor::Owned(custody, home) => {
                unsafe { custody.claim_successor(held, home, target, peer) }?
            }
        };
        // Nothing can reject the unchanged nomination under this Turn.
        let occupancy = held
            .access(&room.state)
            .expect("original Room")
            .prepare_occupancy(candidate)
            .expect("validated preparation");
        local.prepare_peer(occupancy);
        Ok::<_, Error>((occupancy, installation))
    })??;
    Ok(Some(PeerDispatch {
        units,
        room,
        dispatchers,
        local,
        occupancy,
        target,
        peer,
        installation,
    }))
}

impl PeerDispatch<'_, '_> {
    pub fn occupancy(&self) -> Occupancy {
        self.occupancy
    }

    /// Issue or continue the actual target installation. Keep this original
    /// duty on every failure; no Room release is performed here.
    pub fn install(&mut self) -> Result<(), SwitchError> {
        if !self.local.prepared_peer(self.occupancy) {
            return Err(SwitchError::Current);
        }
        unsafe { self.installation.install() }
    }

    /// Arm the original Unit only after the exact peer is actually current.
    pub fn enter(&mut self, terminal: Terminal) -> Result<(), Error> {
        let Self {
            units,
            room,
            dispatchers,
            local,
            occupancy,
            target,
            peer,
            installation,
        } = self;
        let occupancy = *occupancy;
        let target = *target;
        if !local.prepared_peer(occupancy) {
            return Err(Error::Gone);
        }
        let native = installation.installed_target().ok_or(Error::Protection)?;
        if !cooperative_ready_in(Some(native)) {
            return Err(Error::Unsupported);
        }
        let unit = occupancy.unit();
        let (context, start) = prepared::joint(units, room, target, |held| {
            target.check_peer(held, peer)?;
            prepared::check_current(held, target, native)?;
            let (unit_records, room_state) = held
                .access_pair(&units.state, &room.state)
                .expect("original Unit and Room");
            let (binding, context) = prepared::original(unit_records, unit, target)?;
            let start = Start {
                units,
                room,
                dispatchers: dispatchers.records(),
                terminal,
                entry: binding.entry,
                funded: None,
                segment: false,
                stoppable: binding.stoppable,
            };
            room_state.arm_prepared(occupancy)?;
            local.arm_peer(occupancy, native);
            Ok((context, start))
        })?;
        unsafe { local.enter_peer(occupancy, context, (&raw const start).cast()) };
        Ok(())
    }

    /// Retire the original target peer's native use and confirm the
    /// predecessor. Even an unentered target can owe native maintenance.
    pub fn restore(&mut self) -> Result<(), SwitchError> {
        unsafe { self.installation.withdraw() }
    }

    /// Open real Leave for ordinary settlement only after K is confirmed.
    /// An unentered occupancy instead returns directly to Room.
    pub fn finish(self) -> Result<Option<Occupancy>, (Error, Self)> {
        if !self.installation.restored_predecessor() {
            return Err((Error::Protection, self));
        }
        let occupancy = self.occupancy;
        if self.local.prepared_peer(occupancy) {
            match self
                .room
                .state
                .acquire(|room| room.withdraw_prepared(occupancy))
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err((error.into(), self)),
                Err(error) => return Err((error.into(), self)),
            }
        }
        Ok(self.local.release_peer(occupancy).then_some(occupancy))
    }
}

native_fixture! {
    #[path = "../../../tests/metal/memory/mmu/internal/issued_dispatch.rs"]
    mod verification;
}
