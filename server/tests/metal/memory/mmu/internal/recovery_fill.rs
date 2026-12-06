//! Fill and open a fresh resident Cell from independent RAM backing.
use super::*;

pub(super) struct Fill<'a> {
    pub evidence_supply: &'static PendPool<ContentEvidencePermit>,
    pub cell_supply: &'static PendPool<CellPermit>,
    pub flat: &'a Flat,
    pub stage: &'a Flat,
    pub backing: Maintained,
    pub control: MaintenanceControl,
    pub allowance: &'a Allowance,
    pub candidate_ram: PhysicalRange,
    pub mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    pub candidate_cell_slot: &'static CellSlot,
    pub home: limen_server::basis::cage::Directory<'a>,
    pub candidate_hold: RecoveryHolding,
    pub authority: RecoveryHolding,
    pub current: RecoveryHolding,
    pub settlement_release: RecoveryHolding,
    pub select: RecoveryHolding,
    pub bytes: ByteRange,
    pub page: PageOffset,
    pub context: limen_server::basis::nest::ContextId,
    #[cfg(target_arch = "riscv64")]
    pub peer: limen_server::basis::nest::ContextId,
    pub qualification: limen_server::basis::nest::QualificationId,
}
pub(super) struct Restored {
    pub allocation: AllocationId,
    pub cell: CellId,
    pub held: HeldAt,
    pub object: Published<CellObject>,
    pub grants: NativeGrants,
    pub publication: ContentPublication,
    pub restored_decision: flat::ContentDecision,
    pub backing_after: AccessId,
}
impl Fill<'_> {
    #[inline(never)]
    pub(super) unsafe fn restore(&self, cycle: usize) -> Restored {
        let supply = self.cell_supply;
        let (allocation, cell, object, input, ticket) = unsafe { self.candidate(cycle) };
        let restored = unsafe { copy(self.stage, self.backing, self.flat, input) };
        let (publication, restored_decision) = self.open(cycle, &object, input, ticket, restored);
        input.authority.release().unwrap();
        cell_authority::root(supply, &object, input.authority.pend_id())
            .reclaim(Fast)
            .unwrap();
        let request = |context| {
            cell::AccessRequest::for_admitted(context, self.qualification, Rights::READ_WRITE)
        };
        let (primary, _) = object
            .issue_access(
                RootSupply::new(supply, &RECOVERED_PRIMARY),
                self.bytes,
                request(self.context),
                Fast,
            )
            .unwrap();
        #[cfg(target_arch = "riscv64")]
        let (peer, _) = object
            .issue_access(
                RootSupply::new(supply, &RECOVERED_PEER),
                self.bytes,
                request(self.peer),
                Fast,
            )
            .unwrap();
        Restored {
            allocation,
            cell,
            held: input.held,
            object,
            grants: NativeGrants {
                primary,
                #[cfg(target_arch = "riscv64")]
                peer,
            },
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
        Published<CellObject>,
        Maintained,
        MaintenanceRequestId,
    ) {
        let supply = self.cell_supply;
        let Self {
            allowance,
            candidate_ram,
            mapped,
            candidate_cell_slot,
            home,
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
        let (object, (held, round, ticket)) = flat
            .create_shared_candidate(
                page,
                home,
                &RECOVERED_CELL,
                &RECOVERED_RETURN,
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
        assert!(matches!(
            object.issue_access(
                RootSupply::new(supply, &RECOVERED_PRIMARY),
                bytes,
                cell::AccessRequest::for_admitted(context, self.qualification, Rights::READ),
                Fast
            ),
            Err(cell::Error::Shut)
        ));
        assert_eq!(NATIVE_ACCESS.observe(), Ok(None));

        assert_eq!(RECOVERED_RETURN.reservation(), Ok(Some(cell)));
        let (physical, _) = object
            .issue_access(
                RootSupply::new(supply, &RECOVERED_BYTES),
                bytes,
                COPY.access_request(round, Rights::WRITE),
                Fast,
            )
            .unwrap();
        let input = MaintenanceSlice {
            held,
            round,
            after: None,
            control,
            authority: physical,
            range: bytes,
        };
        (allocation, cell, object, input, ticket)
    }

    #[inline(never)]
    fn open(
        &self,
        cycle: usize,
        object: &Published<CellObject>,
        input: Maintained,
        ticket: MaintenanceRequestId,
        restored: [AccessId; 2],
    ) -> (ContentPublication, flat::ContentDecision) {
        let supply = self.cell_supply;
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
            self.evidence_supply,
        );
        let publication = ContentPublication {
            decision: restore.decision,
            version,
        };
        assert!(
            flat.select_recoverable_shared(
                held,
                publication,
                &select,
                input.authority,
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
        assert!(matches!(
            object.issue_access(
                RootSupply::new(supply, &RECOVERED_PRIMARY),
                bytes,
                cell::AccessRequest::for_admitted(context, self.qualification, Rights::READ),
                Fast
            ),
            Err(cell::Error::Shut)
        ));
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
