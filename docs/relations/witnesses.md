# Flat and Nest test index

[Method and scope](README.md) · [Flat](flat.md) · [Nest](nest.md)

Each link opens a test or guest routine. Host rows name separately executed
Rust tests. Seventeen guest routines run in RV64 `owned-root` and one in
`zero-native`. Multiple routines can contribute to the same serial marker.
Check the assertions in the linked routine as well.

## Host

| ID | Test | Module |
| --- | --- | --- |
| H01 | [`publication_and_retirement_keep_one_instance_and_the_original_receipt`](../../server/tests/basis/flat/instance.rs#L44) | `basis/flat/instance` |
| H02 | [`final_flat_instance_retires_even_when_no_successor_can_publish`](../../server/tests/basis/flat/instance.rs#L207) | `basis/flat/instance` |
| H03 | [`same_flat_slot_rejects_old_held_at_while_original_returns_are_pending`](../../server/tests/basis/flat/instance_reuse.rs#L56) | `basis/flat/instance_reuse` |
| H04 | [`delete_rechecks_the_first_remaining_range_after_a_blocked_return_and_an_independent_exit`](../../server/tests/basis/flat/instance_reuse.rs#L135) | `basis/flat/instance_reuse` |
| H05 | [`flat_transfers_original_disposition_and_preserves_preparations`](../../server/tests/utils/allocator/source.rs#L1074) | `utils/allocator/source` |
| H06 | [`shared_cell_can_leave_both_flats_after_the_original_cage_retires`](../../server/tests/basis/flat/shared.rs#L596) | `basis/flat/shared` |
| H07 | [`cancellation_blocks_reuse_until_the_last_waiter_returns`](../../server/tests/basis/flat/result.rs#L5) | `basis/flat/result` |
| H08 | [`only_a_readable_result_survives_settlement_and_waiters_block_acknowledgement`](../../server/tests/basis/flat/result.rs#L28) | `basis/flat/result` |
| H09 | [`exhausted_observers_leave_work_and_the_prior_count_intact`](../../server/tests/basis/flat/result.rs#L59) | `basis/flat/result` |
| H10 | [`flat_maintenance_delivery_preserves_authority_and_holding_identity`](../../server/tests/basis/flat/cage_maintenance.rs#L19) | `basis/flat/cage_maintenance` |
| H11 | [`flat_maintenance_drains_reopens_and_releases_the_original_round`](../../server/tests/utils/allocator/source.rs#L1086) | `utils/allocator/source` |
| H12 | [`maintenance_copy_preflights_both_real_cells_and_settles_their_original_accesses`](../../server/tests/utils/allocator/source.rs#L3438) | `utils/allocator/source` |
| H13 | [`maintenance_copy_rejects_one_shared_edge_slot_without_adopting_either_side`](../../server/tests/utils/allocator/source.rs#L3466) | `utils/allocator/source` |
| H14 | [`maintenance_copy_counts_both_disjoint_maximum_holding_paths_and_byte_grants`](../../server/tests/utils/allocator/source.rs#L3456) | `utils/allocator/source` |
| H15 | [`maintenance_copy_preserves_both_quiescent_cells_when_nodes_are_insufficient`](../../server/tests/utils/allocator/source.rs#L3445) | `utils/allocator/source` |
| H16 | [`flat_conversion_retains_original_results_and_exact_refunds`](../../server/tests/utils/allocator/flat_conversion.rs#L725) | `utils/allocator/flat_conversion` |
| H17 | [`multiway_conversion_preserves_order_and_refunds_the_original_source`](../../server/tests/utils/allocator/flat_conversion.rs#L746) | `utils/allocator/flat_conversion` |
| H18 | [`replacement_charges_every_output_before_consuming_any_slot`](../../server/tests/utils/allocator/flat_conversion.rs#L735) | `utils/allocator/flat_conversion` |
| H19 | [`conversion_cannot_cancel_an_original_shared_return`](../../server/tests/utils/allocator/flat_conversion.rs#L885) | `utils/allocator/flat_conversion` |
| H20 | [`history_rebuilds_both_scopes_without_a_live_slot_or_cell`](../../server/tests/basis/flat/conversion.rs#L95) | `basis/flat/conversion` |
| H21 | [`replays_only_the_original_result_published_before_failed_discovery`](../../server/tests/basis/flat/conversion.rs#L58) | `basis/flat/conversion` |
| H22 | [`exact_group_publishes_empty_recoverable_flat_and_the_actual_delete_owner`](../../server/tests/basis/flat/recoverable.rs#L8) | `basis/flat/recoverable` |
| H23 | [`a_short_original_root_preserves_the_entire_private_group`](../../server/tests/basis/flat/recoverable.rs#L408) | `basis/flat/recoverable` |
| H24 | [`decisions_preserve_original_boundaries_and_history_across_reuse`](../../server/tests/basis/flat/content.rs#L398) | `basis/flat/content` |
| H25 | [`candidate_starts_closed_and_original_withdrawal_refunds_its_real_page`](../../server/tests/basis/flat/recoverable_integration.rs#L93) | `basis/flat/recoverable_integration` |
| H26 | [`losing_all_content_history_authority_keeps_the_original_flat_shutting`](../../server/tests/basis/flat/recoverable_integration.rs#L98) | `basis/flat/recoverable_integration` |
| H27 | [`acknowledge_before_candidate_withdrawal_and_reissue_the_same_flat_in_both_modes`](../../server/tests/basis/flat/recoverable_integration.rs#L103) | `basis/flat/recoverable_integration` |
| H28 | [`shared_candidate_withdrawal_uses_original_return_even_after_root_retires`](../../server/tests/basis/flat/recoverable_integration.rs#L649) | `basis/flat/recoverable_integration` |
| H29 | [`restore_consumes_exact_evidence_and_reports_the_original_publication`](../../server/tests/basis/flat/recoverable_integration.rs#L834) | `basis/flat/recoverable_integration` |
| H30 | [`accepted_delete_preserves_the_original_resident_without_live_release`](../../server/tests/basis/flat/recoverable_integration.rs#L841) | `basis/flat/recoverable_integration` |
| H31 | [`revoking_preserve_evidence_does_not_consume_the_delete_head`](../../server/tests/basis/flat/recoverable_integration.rs#L855) | `basis/flat/recoverable_integration` |
| H32 | [`concurrent_delete_and_controlled_release_return_one_resident`](../../server/tests/basis/flat/recoverable_integration.rs#L862) | `basis/flat/recoverable_integration` |
| H33 | [`select_covers_the_half_open_byte_window_without_rounding_past_its_end`](../../server/tests/basis/flat/snapshot.rs#L24) | `basis/flat/snapshot` |
| H34 | [`snapshot_never_redirects_a_read_to_another_owner_or_a_reused_instance`](../../server/tests/basis/flat/snapshot.rs#L127) | `basis/flat/snapshot` |
| H35 | [`management_shortage_preserves_publication_and_returned_origin_recovers_root`](../../server/tests/basis/nest/construction.rs#L53) | `basis/nest/construction` |
| H36 | [`deck_issue_and_derivation_settle_the_original_typed_pool`](../../server/tests/basis/nest/construction.rs#L183) | `basis/nest/construction` |
| H37 | [`exhausted_storage_rejects_publication_and_late_directory_installation`](../../server/tests/basis/nest/construction.rs#L427) | `basis/nest/construction` |
| H38 | [`close_rechecks_both_original_endpoints_before_touching_a_reused_position`](../../server/tests/basis/nest/link.rs#L13) | `basis/nest/link` |
| H39 | [`retry_keeps_observers_but_rejects_stale_attempts_and_reused_slots`](../../server/tests/basis/nest/recovery_attempt.rs#L68) | `basis/nest/recovery_attempt` |
| H40 | [`exhausted_request_identity_skips_only_its_own_position`](../../server/tests/basis/nest/recovery_attempt.rs#L252) | `basis/nest/recovery_attempt` |
| H41 | [`span_shutdown_does_not_release_the_reserved_range`](../../server/tests/basis/nest/span.rs#L18) | `basis/nest/span` |
| H42 | [`span_lookup_and_source_withdrawal_preserve_reservation_identity`](../../server/tests/basis/nest/span.rs#L58) | `basis/nest/span` |
| H43 | [`guard_occupies_the_span_but_never_authorizes_a_leaf`](../../server/tests/basis/nest/span.rs#L116) | `basis/nest/span` |
| H44 | [`blocked_retirement_keeps_its_range_and_advances_past_reused_slots`](../../server/tests/basis/nest/span.rs#L138) | `basis/nest/span` |
| H45 | [`span_slots_keep_local_generations_across_real_nest_republication`](../../server/tests/basis/nest/span.rs#L190) | `basis/nest/span` |
| H46 | [`an_appointed_user_deck_cannot_follow_a_reused_position_or_a_foreign_parent`](../../server/tests/basis/nest/bond.rs#L6) | `basis/nest/bond` |
| H47 | [`rejected_queue_publication_keeps_owner_and_both_roles_share_one_origin`](../../server/tests/basis/nest/delivery_publication.rs#L13) | `basis/nest/delivery_publication` |
| H48 | [`the_last_notice_never_reopens_the_sequence_after_receive`](../../server/tests/basis/nest/delivery_publication.rs#L102) | `basis/nest/delivery_publication` |
| H49 | [`closing_a_private_queue_permanently_withdraws_publication`](../../server/tests/basis/nest/delivery_publication.rs#L118) | `basis/nest/delivery_publication` |
| H50 | [`completion_preserves_only_the_exact_original_projection_and_revision`](../../server/tests/basis/nest/memo.rs#L74) | `basis/nest/memo` |
| H51 | [`a_retained_interval_cannot_gain_lose_or_exchange_its_parent`](../../server/tests/basis/nest/memo.rs#L112) | `basis/nest/memo` |
| H52 | [`supplied_capacity_cannot_import_a_fabricated_exclusion`](../../server/tests/basis/nest/memo.rs#L188) | `basis/nest/memo` |
| H53 | [`a_revoked_span_visits_only_its_own_retained_memos_without_starvation`](../../server/tests/basis/nest/memo.rs#L220) | `basis/nest/memo` |
| H54 | [`revocation_needs_no_memo_supply_for_an_unmapped_span`](../../server/tests/basis/nest/memo.rs#L275) | `basis/nest/memo` |
| H55 | [`pending_native_edit_retains_material_and_refuses_a_reused_position`](../../server/tests/basis/nest/memo.rs#L289) | `basis/nest/memo` |
| H56 | [`protection_commit_returns_the_original_material`](../../server/tests/basis/nest/lifecycle.rs#L9) | `basis/nest/lifecycle` |
| H57 | [`memo_closure_keeps_interrupted_protection_until_settlement`](../../server/tests/basis/nest/lifecycle.rs#L35) | `basis/nest/lifecycle` |
| H58 | [`removing_the_last_view_closes_admission_before_retirement`](../../server/tests/basis/nest/lifecycle.rs#L88) | `basis/nest/lifecycle` |
| H59 | [`removing_the_first_view_keeps_the_next_admitted_member`](../../server/tests/basis/nest/lifecycle.rs#L106) | `basis/nest/lifecycle` |
| H60 | [`only_the_original_access_pair_can_change_a_protection_revision`](../../server/tests/basis/nest/lifecycle.rs#L130) | `basis/nest/lifecycle` |
| H61 | [`rediscovery_rejects_a_new_target_even_after_an_immediate_close`](../../server/tests/basis/nest/lifecycle.rs#L187) | `basis/nest/lifecycle` |
| H62 | [`both_profiles_retain_private_and_published_seats_to_their_own_exit`](../../server/tests/basis/nest/seat.rs#L10) | `basis/nest/seat` |
| H63 | [`counted_seat_blocks_drain_after_the_private_reservation_rolls_back`](../../server/tests/basis/nest/seat.rs#L57) | `basis/nest/seat` |
| H64 | [`tracked_reservation_blocks_drain_after_the_published_unit_leaves`](../../server/tests/basis/nest/seat.rs#L62) | `basis/nest/seat` |
| H65 | [`retained_use_positions_require_the_same_original_cell_generation`](../../server/tests/basis/cell/mod.rs#L152) | `basis/cell/mod` |
| H66 | [`parent_closure_covers_every_link_without_overwriting_individual_requests`](../../server/tests/basis/nest/link.rs#L109) | `basis/nest/link` |
| H67 | [`neither_a_missing_head_nor_a_zero_count_alone_allows_reclamation`](../../server/tests/utils/list.rs#L87) | `utils/list` |
| H68 | [`history_search_respects_budget_and_keeps_a_foreign_cursor_intact`](../../server/tests/basis/flat/content.rs#L358) | `basis/flat/content` |
| H69 | [`losing_all_content_history_authority_keeps_the_original_flat_shutting`](../../server/tests/basis/flat/recoverable_integration.rs#L98) | `basis/flat/recoverable_integration` |
| H70 | [`projection_preserves_target_presence_through_interrupted_protection`](../../server/tests/basis/nest/lifecycle.rs#L161) | `basis/nest/lifecycle` |
| H71 | [`failed_cancellation_and_withdrawal_keep_distinct_effect_slots`](../../server/tests/basis/cell/mod.rs#L396) | `basis/cell/mod` |
| H72 | [`equal_directory_keys_cannot_exchange_use_targets_or_parents`](../../server/tests/basis/nest/memo.rs#L16) | `basis/nest/memo` |
| H73 | [`the_same_pool_retains_ended_records_for_inspect_grants`](../../server/tests/basis/unit/record.rs#L280) | `basis/unit/record` |
| H74 | [`closing_queue_keeps_its_identity_until_retirement_then_rejects_old_generation`](../../server/tests/basis/copy/mod.rs#L544) | `basis/copy/mod` |
| H75 | [`control_publication_is_unique_and_original_roots_retire_after_shut`](../../server/tests/basis/ordinary_ram/control_publication.rs#L13) | `basis/ordinary_ram/control_publication` |

## RV64 guest

| ID | Test | Serial evidence |
| --- | --- | --- |
| G01 | [`check_maintenance`](../../server/tests/metal/memory/mmu/internal/mapping.rs#L2013) | `owned-root / PASS cell-maintenance` |
| G02 | [`check`](../../server/tests/basis/nest/zero_native.rs#L45) | `zero-native / stack,zero-native,` |
| G03 | [`check_closed_qualification`](../../server/tests/basis/nest/installation.rs#L135) | `owned-root / PASS qualification-close` |
| G04 | [`check_delivery`](../../server/tests/basis/nest/delivery.rs#L183) | `owned-root / PASS logical-fault-delivery` |
| G05 | [`check_fifo`](../../server/tests/basis/nest/delivery.rs#L506) | `owned-root / PASS fault-queue` |
| G06 | [`retire_delivery`](../../server/tests/basis/nest/delivery.rs#L648) | `owned-root / PASS ram-pager` |
| G07 | [`check_deliveries`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L225) | `owned-root / PASS original User load/store left through Pager` |
| G08 | [`check_user`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L746) | `owned-root / PASS original User load/store left through Pager` |
| G09 | [`protect_during_close`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/distinct.rs#L701) | `owned-root / PASS qualification-close` |
| G10 | [`check`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/shared_device.rs#L13) | `owned-root / PASS shared-device` |
| G11 | [`check_translations`](../../server/tests/metal/memory/mmu/internal/mapping.rs#L476) | `owned-root / PASS ordinary cell publication` |
| G12 | [`check_expansion_retirement`](../../server/tests/metal/memory/mmu/internal/mapping.rs#L3386) | `owned-root / PASS mapping-retirement` |
| G13 | [`start`](../../server/tests/metal/memory/mmu/internal/ram_pager.rs#L72) | `owned-root / PASS ram-pager` |
| G14 | [`check`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/external_view.rs#L180) | `owned-root / PASS nest-device-projection` |
| G15 | [`check_publication`](../../server/tests/metal/memory/mmu/internal/recovery_publish.rs#L463) | `owned-root / PASS recovery-publish` |
| G16 | [`exercise`](../../server/tests/metal/memory/mmu/internal/shared_recovery.rs#L227) | `owned-root / PASS shared-recovery` |
| G17 | [`check_user_publication`](../../server/tests/metal/memory/mmu/internal/recovery_publish.rs#L336) | `owned-root / PASS fixed User recovery source publishes` |
| G18 | [`check_cancelled_wait`](../../server/tests/metal/memory/mmu/internal/ram_pager.rs#L408) | `owned-root / PASS ram-pager` |
