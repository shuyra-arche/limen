//! Fill and open a fresh resident Cell from independent RAM backing.
use super::*;

pub(super) struct Fill<'a> {
    pub flat: &'a Flat,
    pub stage: &'a Flat,
    pub backing: MaintenanceSlice<MaintenanceControl>,
    pub control: MaintenanceControl,
    pub allowance: &'a Allowance,
    pub candidate_ram: PhysicalRange,
    pub mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    pub candidate_cell_slot: &'static CellSlot,
    pub candidate_hold: RecoveryHolding,
    pub authority: RecoveryHolding,
    pub current: RecoveryHolding,
    pub settlement_release: RecoveryHolding,
    pub select: RecoveryHolding,
    pub bytes: ByteRange,
    pub page: PageOffset,
    pub context: limen_server::basis::nest::ContextId,
    pub qualification: limen_server::basis::nest::QualificationId,
}
pub(super) struct Restored {
    pub allocation: AllocationId,
    pub cell: CellId,
    pub input: MaintenanceSlice<MaintenanceControl>,
    pub publication: ContentPublication,
    pub restored_decision: flat::ContentDecision,
    pub backing_after: AccessId,
}
impl Fill<'_> {
    #[inline(never)]
    pub(super) unsafe fn restore(&self, cycle: usize) -> Restored {
        let (allocation, cell, input, ticket) = unsafe { self.candidate(cycle) };
        let restored = unsafe { copy(self.stage, self.backing, self.flat, input) };
        let (publication, restored_decision) = self.open(cycle, cell, input, ticket, restored);
        Restored {
            allocation,
            cell,
            input,
            publication,
            restored_decision,
            backing_after: restored[0],
        }
    }

    #[inline(never)]
    unsafe fn candidate(
        &self,
        cycle: usize,
    ) -> (
        AllocationId,
        CellId,
        MaintenanceSlice<MaintenanceControl>,
        MaintenanceRequestId,
    ) {
        let Self {
            allowance,
            candidate_ram,
            mapped,
            candidate_cell_slot,
            flat,
            candidate_hold,
            authority,
            current,
            settlement_release,
            page,
            context,
            bytes,
            control,
            ..
        } = *self;
        let (spending, closing, allocation, material) = unsafe {
            candidate_input(
                &CANDIDATE_SPENDING[cycle],
                &CANDIDATE_ALLOCATION[cycle],
                allowance,
                candidate_ram,
                mapped,
            )
        };
        let (held, round, ticket) = flat
            .create_candidate(
                page,
                &RECOVERED_CELL,
                candidate_cell_slot,
                spending,
                material,
                &candidate_hold,
                &authority,
                &current,
                settlement_release.reference(),
                &CANDIDATE_MAINTENANCE,
                Fast,
            )
            .unwrap_or_else(|(_, error)| panic!("original closed Candidate: {error:?}"));
        closing.revoke().unwrap();
        spending.release().unwrap();
        let original = flat.inspect(page).unwrap().unwrap();
        assert_eq!(original.held, held);
        let cell = original.cell;
        assert_eq!(original.physical, candidate_ram);
        assert_eq!(
            flat.maintenance_phase(held, round, Fast),
            Ok(MaintenancePhase::Quiescent { after: None })
        );
        assert_eq!(
            RECOVERED_CELL.prepare(
                cell,
                bytes,
                cell::AccessRequest::for_admitted(context, self.qualification, Rights::READ),
                &NATIVE_ACCESS,
                Fast
            ),
            Err(cell::Error::Shut)
        );
        assert_eq!(NATIVE_ACCESS.observe(), Ok(None));

        let input = MaintenanceSlice {
            held,
            round,
            after: None,
            control,
            authority: &RECOVERED_CELL,
            range: bytes,
        };
        (allocation, cell, input, ticket)
    }

    #[inline(never)]
    fn open(
        &self,
        cycle: usize,
        cell: CellId,
        input: MaintenanceSlice<MaintenanceControl>,
        ticket: MaintenanceRequestId,
        restored: [AccessId; 2],
    ) -> (ContentPublication, flat::ContentDecision) {
        let Self {
            flat,
            authority,
            select,
            bytes,
            context,
            current,
            ..
        } = *self;
        let (held, round) = (input.held, input.round);
        let restore_boundary = ContentBoundary {
            held,
            maintenance: round,
            after: Some(restored[1]),
        };
        let version = NonZeroU64::new(1).unwrap();

        let restore = confirm(
            flat,
            &authority,
            ContentSpec {
                boundary: restore_boundary,
                action: ContentAction::Restore(version),
            },
            2 * cycle,
        );
        let publication = ContentPublication {
            decision: restore.decision,
            version,
        };
        assert!(
            flat.select_recoverable(
                held,
                publication,
                &select,
                &RECOVERED_CELL,
                bytes,
                cell::AccessRequest::for_admitted(context, self.qualification, Rights::READ),
                &NATIVE_ACCESS,
                Fast
            )
            .is_err()
        );
        assert!(
            flat.open_content(
                ContentBoundary {
                    after: Some(restored[0]),
                    ..restore_boundary
                },
                ticket,
                &current,
                restore.decision,
                &restore.evidence,
                Fast
            )
            .is_err()
        );
        assert_eq!(
            RECOVERED_CELL.prepare(
                cell,
                bytes,
                cell::AccessRequest::for_admitted(context, self.qualification, Rights::READ),
                &NATIVE_ACCESS,
                Fast
            ),
            Err(cell::Error::Shut)
        );
        flat.open_content(
            restore_boundary,
            ticket,
            &current,
            restore.decision,
            &restore.evidence,
            Fast,
        )
        .unwrap();
        maintenance_done(restore_boundary, ticket, MaintenanceResult::Opened);
        let restored_decision = flat
            .inspect_content(&authority, restore.decision, Fast)
            .unwrap();
        assert_eq!(restored_decision.state, ContentState::Restored(publication));
        restore.release();
        (publication, restored_decision)
    }
}
