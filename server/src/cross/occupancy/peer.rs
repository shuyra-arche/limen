//! Exact ordinary execution through a published RV64 target peer.

use super::{Error, entry::Start, prepared};
use crate::{
    basis::{
        cell::table::CellPage,
        room::{Occupancy, Room},
    },
    cross::{
        continuation::{UnitPool, with_unit_room},
        custody::internal::Binding,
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
    let (processor, local) = prepared::dispatcher(units, room, dispatchers)?;
    if !local.can_prepare() {
        return Err(Error::Busy);
    }
    let (_, predecessor) = kernel.installed().ok_or(Error::Protection)?;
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
    let (occupancy, installation) = prepared::joint(units, room, target, |held| {
        target.check_peer(held, peer)?;
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("original Unit and Room");
        room.check_preparation(candidate)?;
        prepared::original(units, candidate.unit(), target)?;
        let installation =
            unsafe { peer.bind_over(kernel) }.map_err(crate::basis::nest::Error::Switch)?;
        // Nothing can reject the unchanged nomination under this Turn.
        let occupancy = room
            .prepare_occupancy(candidate)
            .expect("validated preparation");
        local.prepare_peer(occupancy);
        Ok((occupancy, installation))
    })?;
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
                native: Some(native),
                units,
                room,
                dispatchers: dispatchers.records,
                terminal,
                entry: binding.entry,
                funded: None,
                segment: false,
                stoppable: binding.stoppable,
            };
            room_state.arm_prepared(occupancy)?;
            local.arm_peer(occupancy);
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
