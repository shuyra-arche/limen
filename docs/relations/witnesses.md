# Flat and Nest test index

[Method and scope](README.md) · [Flat](flat.md) · [Nest](nest.md)

Each link opens a test or guest routine. Host rows name separately executed
Rust tests. Seventeen guest routines run in RV64 `owned-root` and one in
`zero-native`. Multiple routines can contribute to the same serial marker.
Check the assertions in the linked routine as well.

## Host

| ID | Test | Module |
| --- | --- | --- |
| H01 | [`publication_and_retirement_keep_one_instance_and_the_original_receipt`](../../server/tests/basis/hold/instance.rs#L44) | `basis/hold/instance` |
| H02 | [`final_flat_instance_retires_even_when_no_successor_can_publish`](../../server/tests/basis/hold/instance.rs#L207) | `basis/hold/instance` |
| H03 | [`same_flat_slot_rejects_old_held_at_while_original_returns_are_pending`](../../server/tests/basis/hold/instance_reuse.rs#L73) | `basis/hold/instance_reuse` |
| H04 | [`delete_rechecks_the_first_remaining_range_after_a_blocked_return_and_an_independent_exit`](../../server/tests/basis/hold/instance_reuse.rs#L152) | `basis/hold/instance_reuse` |
| H05 | [`flat_transfers_original_disposition_and_preserves_preparations`](../../server/tests/utils/allocator/source.rs#L1073) | `utils/allocator/source` |
| H06 | [`shared_cell_can_leave_both_flats_after_the_original_cage_retires`](../../server/tests/basis/hold/shared.rs#L613) | `basis/hold/shared` |
| H07 | [`cancellation_blocks_reuse_until_the_last_waiter_returns`](../../server/tests/basis/hold/result.rs#L5) | `basis/hold/result` |
| H08 | [`only_a_readable_result_survives_settlement_and_waiters_block_acknowledgement`](../../server/tests/basis/hold/result.rs#L28) | `basis/hold/result` |
| H09 | [`exhausted_observers_leave_work_and_the_prior_count_intact`](../../server/tests/basis/hold/result.rs#L59) | `basis/hold/result` |
| H10 | [`flat_maintenance_delivery_preserves_authority_and_holding_identity`](../../server/tests/care/cage.rs#L19) | `care/cage` |
| H11 | [`flat_maintenance_drains_reopens_and_releases_the_original_round`](../../server/tests/utils/allocator/source.rs#L1085) | `utils/allocator/source` |
| H12 | [`maintenance_copy_preflights_both_real_cells_and_settles_their_original_accesses`](../../server/tests/utils/allocator/source.rs#L3412) | `utils/allocator/source` |
| H13 | [`maintenance_copy_rejects_one_shared_edge_slot_without_adopting_either_side`](../../server/tests/utils/allocator/source.rs#L3440) | `utils/allocator/source` |
| H14 | [`maintenance_copy_counts_both_disjoint_maximum_holding_paths_and_byte_grants`](../../server/tests/utils/allocator/source.rs#L3430) | `utils/allocator/source` |
| H15 | [`maintenance_copy_preserves_both_quiescent_cells_when_nodes_are_insufficient`](../../server/tests/utils/allocator/source.rs#L3419) | `utils/allocator/source` |
| H16 | [`flat_conversion_retains_original_results_and_exact_refunds`](../../server/tests/utils/allocator/flat_conversion.rs#L729) | `utils/allocator/flat_conversion` |
| H17 | [`multiway_conversion_preserves_order_and_refunds_the_original_source`](../../server/tests/utils/allocator/flat_conversion.rs#L750) | `utils/allocator/flat_conversion` |
| H18 | [`replacement_charges_every_output_before_consuming_any_slot`](../../server/tests/utils/allocator/flat_conversion.rs#L739) | `utils/allocator/flat_conversion` |
| H19 | [`conversion_cannot_cancel_an_original_shared_return`](../../server/tests/utils/allocator/flat_conversion.rs#L889) | `utils/allocator/flat_conversion` |
| H20 | [`history_rebuilds_both_scopes_without_a_live_slot_or_cell`](../../server/tests/basis/hold/conversion.rs#L95) | `basis/hold/conversion` |
| H21 | [`replays_only_the_original_result_published_before_failed_discovery`](../../server/tests/basis/hold/conversion.rs#L58) | `basis/hold/conversion` |
| H22 | [`exact_group_publishes_empty_recoverable_flat_and_the_actual_delete_owner`](../../server/tests/basis/hold/recoverable.rs#L8) | `basis/hold/recoverable` |
| H23 | [`a_short_original_root_preserves_the_entire_private_group`](../../server/tests/basis/hold/recoverable.rs#L420) | `basis/hold/recoverable` |
| H24 | [`decisions_preserve_original_boundaries_and_history_across_reuse`](../../server/tests/basis/hold/content.rs#L400) | `basis/hold/content` |
| H25 | [`candidate_starts_closed_and_original_withdrawal_refunds_its_real_page`](../../server/tests/basis/hold/recoverable_integration.rs#L93) | `basis/hold/recoverable_integration` |
| H26 | [`losing_all_content_history_authority_keeps_the_original_flat_shutting`](../../server/tests/basis/hold/recoverable_integration.rs#L98) | `basis/hold/recoverable_integration` |
| H27 | [`acknowledge_before_candidate_withdrawal_and_reissue_the_same_flat_in_both_modes`](../../server/tests/basis/hold/recoverable_integration.rs#L103) | `basis/hold/recoverable_integration` |
| H28 | [`shared_candidate_withdrawal_uses_original_return_even_after_root_retires`](../../server/tests/basis/hold/recoverable_integration.rs#L658) | `basis/hold/recoverable_integration` |
| H29 | [`restore_consumes_exact_evidence_and_reports_the_original_publication`](../../server/tests/basis/hold/recoverable_integration.rs#L843) | `basis/hold/recoverable_integration` |
| H30 | [`accepted_delete_preserves_the_original_resident_without_live_release`](../../server/tests/basis/hold/recoverable_integration.rs#L850) | `basis/hold/recoverable_integration` |
| H31 | [`revoking_preserve_evidence_does_not_consume_the_delete_head`](../../server/tests/basis/hold/recoverable_integration.rs#L864) | `basis/hold/recoverable_integration` |
| H32 | [`concurrent_delete_and_controlled_release_return_one_resident`](../../server/tests/basis/hold/recoverable_integration.rs#L871) | `basis/hold/recoverable_integration` |
| H33 | [`select_covers_the_half_open_byte_window_without_rounding_past_its_end`](../../server/tests/basis/hold/snapshot.rs#L24) | `basis/hold/snapshot` |
| H34 | [`snapshot_never_redirects_a_read_to_another_owner_or_a_reused_instance`](../../server/tests/basis/hold/snapshot.rs#L127) | `basis/hold/snapshot` |
| H35 | [`management_shortage_preserves_publication_and_returned_origin_recovers_root`](../../server/tests/basis/mapping/construction.rs#L53) | `basis/mapping/construction` |
| H36 | [`deck_issue_and_derivation_settle_the_original_typed_pool`](../../server/tests/basis/mapping/construction.rs#L183) | `basis/mapping/construction` |
| H37 | [`exhausted_storage_rejects_publication_and_late_directory_installation`](../../server/tests/basis/mapping/construction.rs#L427) | `basis/mapping/construction` |
| H38 | [`close_rechecks_both_original_endpoints_before_touching_a_reused_position`](../../server/tests/basis/mapping/link.rs#L13) | `basis/mapping/link` |
| H39 | [`retry_keeps_observers_but_rejects_stale_attempts_and_reused_slots`](../../server/tests/basis/mapping/pager/recovery_attempt.rs#L68) | `basis/mapping/pager/recovery_attempt` |
| H40 | [`exhausted_request_identity_skips_only_its_own_position`](../../server/tests/basis/mapping/pager/recovery_attempt.rs#L249) | `basis/mapping/pager/recovery_attempt` |
| H41 | [`span_shutdown_does_not_release_the_reserved_range`](../../server/tests/basis/mapping/span.rs#L21) | `basis/mapping/span` |
| H42 | [`span_lookup_and_source_withdrawal_preserve_reservation_identity`](../../server/tests/basis/mapping/pager/binding.rs#L10) | `basis/mapping/pager/binding` |
| H43 | [`guard_occupies_the_span_but_never_authorizes_a_leaf`](../../server/tests/basis/mapping/span.rs#L61) | `basis/mapping/span` |
| H44 | [`blocked_retirement_keeps_its_range_and_advances_past_reused_slots`](../../server/tests/basis/mapping/pager/binding.rs#L68) | `basis/mapping/pager/binding` |
| H45 | [`span_slots_keep_local_generations_across_real_nest_republication`](../../server/tests/basis/mapping/span.rs#L83) | `basis/mapping/span` |
| H46 | [`an_appointed_user_deck_cannot_follow_a_reused_position_or_a_foreign_parent`](../../server/tests/basis/mapping/pager/bond.rs#L6) | `basis/mapping/pager/bond` |
| H47 | [`rejected_queue_publication_keeps_owner_and_both_roles_share_one_origin`](../../server/tests/basis/mapping/pager/delivery_publication.rs#L13) | `basis/mapping/pager/delivery_publication` |
| H48 | [`the_last_notice_never_reopens_the_sequence_after_receive`](../../server/tests/basis/mapping/pager/delivery_publication.rs#L102) | `basis/mapping/pager/delivery_publication` |
| H49 | [`closing_a_private_queue_permanently_withdraws_publication`](../../server/tests/basis/mapping/pager/delivery_publication.rs#L118) | `basis/mapping/pager/delivery_publication` |
| H50 | [`completion_preserves_only_the_exact_original_projection_and_revision`](../../server/tests/basis/mapping/memo.rs#L77) | `basis/mapping/memo` |
| H51 | [`a_retained_interval_cannot_gain_lose_or_exchange_its_parent`](../../server/tests/basis/mapping/memo.rs#L115) | `basis/mapping/memo` |
| H52 | [`supplied_capacity_cannot_import_a_fabricated_exclusion`](../../server/tests/basis/mapping/memo.rs#L191) | `basis/mapping/memo` |
| H53 | [`a_revoked_span_visits_only_its_own_retained_memos_without_starvation`](../../server/tests/basis/mapping/memo.rs#L223) | `basis/mapping/memo` |
| H54 | [`revocation_needs_no_memo_supply_for_an_unmapped_span`](../../server/tests/basis/mapping/memo.rs#L278) | `basis/mapping/memo` |
| H55 | [`pending_native_edit_retains_material_and_refuses_a_reused_position`](../../server/tests/basis/mapping/memo.rs#L292) | `basis/mapping/memo` |
| H56 | [`protection_commit_returns_the_original_material`](../../server/tests/basis/mapping/lifecycle.rs#L9) | `basis/mapping/lifecycle` |
| H57 | [`memo_closure_keeps_interrupted_protection_until_settlement`](../../server/tests/basis/mapping/lifecycle.rs#L35) | `basis/mapping/lifecycle` |
| H58 | [`removing_the_last_view_closes_admission_before_retirement`](../../server/tests/basis/mapping/lifecycle.rs#L88) | `basis/mapping/lifecycle` |
| H59 | [`removing_the_first_view_keeps_the_next_admitted_member`](../../server/tests/basis/mapping/lifecycle.rs#L106) | `basis/mapping/lifecycle` |
| H60 | [`only_the_original_access_pair_can_change_a_protection_revision`](../../server/tests/basis/mapping/lifecycle.rs#L130) | `basis/mapping/lifecycle` |
| H61 | [`rediscovery_rejects_a_new_target_even_after_an_immediate_close`](../../server/tests/basis/mapping/lifecycle.rs#L193) | `basis/mapping/lifecycle` |
| H62 | [`both_profiles_retain_private_and_published_seats_to_their_own_exit`](../../server/tests/basis/mapping/seat.rs#L10) | `basis/mapping/seat` |
| H63 | [`counted_seat_blocks_drain_after_the_private_reservation_rolls_back`](../../server/tests/basis/mapping/seat.rs#L57) | `basis/mapping/seat` |
| H64 | [`tracked_reservation_blocks_drain_after_the_published_unit_leaves`](../../server/tests/basis/mapping/seat.rs#L62) | `basis/mapping/seat` |
| H65 | [`retained_use_positions_require_the_same_original_cell_generation`](../../server/tests/basis/material/mod.rs#L173) | `basis/material` |
| H66 | [`parent_closure_covers_every_link_without_overwriting_individual_requests`](../../server/tests/basis/mapping/link.rs#L109) | `basis/mapping/link` |
| H67 | [`neither_a_missing_head_nor_a_zero_count_alone_allows_reclamation`](../../server/tests/utils/list.rs#L87) | `utils/list` |
| H68 | [`history_search_respects_budget_and_keeps_a_foreign_cursor_intact`](../../server/tests/basis/hold/content.rs#L360) | `basis/hold/content` |
| H69 | [`losing_all_content_history_authority_keeps_the_original_flat_shutting`](../../server/tests/basis/hold/recoverable_integration.rs#L98) | `basis/hold/recoverable_integration` |
| H70 | [`projection_preserves_target_presence_through_interrupted_protection`](../../server/tests/basis/mapping/lifecycle.rs#L161) | `basis/mapping/lifecycle` |
| H71 | [`failed_cancellation_and_withdrawal_keep_distinct_effect_slots`](../../server/tests/basis/material/mod.rs#L429) | `basis/material` |
| H72 | [`equal_directory_keys_cannot_exchange_use_targets_or_parents`](../../server/tests/basis/mapping/memo.rs#L16) | `basis/mapping/memo` |
| H73 | [`the_same_pool_retains_ended_records_for_inspect_grants`](../../server/tests/basis/unit/record.rs#L280) | `basis/unit/record` |
| H74 | [`closing_queue_keeps_its_identity_until_retirement_then_rejects_old_generation`](../../server/tests/basis/copy/mod.rs#L544) | `basis/copy` |
| H75 | [`control_publication_is_unique_and_original_roots_retire_after_shut`](../../server/tests/basis/ordinary_ram/control_publication.rs#L13) | `basis/ordinary_ram/control_publication` |
| H76 | [`consent_checks_the_proposed_flat_and_extent_before_first_publication`](../../server/tests/basis/hold/recoverable.rs#L495) | `basis/hold/recoverable` |

## RV64 guest

| ID | Test | Serial evidence |
| --- | --- | --- |
| G01 | [`check_maintenance`](../../server/tests/metal/memory/mmu/internal/mapping.rs#L2042) | `metal/memory/mmu/internal/mapping` |
| G02 | [`check`](../../server/tests/basis/mapping/zero_native.rs#L45) | `basis/mapping/zero_native` |
| G03 | [`check_closed_qualification`](../../server/tests/basis/mapping/installation.rs#L136) | `basis/mapping/installation` |
| G04 | [`check_delivery`](../../server/tests/basis/mapping/pager/delivery.rs#L184) | `basis/mapping/pager/delivery` |
| G05 | [`check_fifo`](../../server/tests/basis/mapping/pager/delivery.rs#L507) | `basis/mapping/pager/delivery` |
| G06 | [`retire_delivery`](../../server/tests/basis/mapping/pager/delivery.rs#L649) | `basis/mapping/pager/delivery` |
| G07 | [`check_deliveries`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L225) | `metal/memory/mmu/riscv64/internal/owned/fault_delivery` |
| G08 | [`check_user`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/fault_delivery.rs#L746) | `metal/memory/mmu/riscv64/internal/owned/fault_delivery` |
| G09 | [`protect_during_close`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/distinct.rs#L708) | `metal/memory/mmu/riscv64/internal/owned/distinct` |
| G10 | [`check`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/shared_device.rs#L13) | `metal/memory/mmu/riscv64/internal/owned/shared_device` |
| G11 | [`check_translations`](../../server/tests/metal/memory/mmu/internal/mapping.rs#L485) | `metal/memory/mmu/internal/mapping` |
| G12 | [`check_expansion_retirement`](../../server/tests/metal/memory/mmu/internal/mapping.rs#L3421) | `metal/memory/mmu/internal/mapping` |
| G13 | [`start`](../../server/tests/metal/memory/mmu/internal/ram_pager.rs#L70) | `metal/memory/mmu/internal/ram_pager` |
| G14 | [`check`](../../server/tests/metal/memory/mmu/riscv64/internal/owned/external_view.rs#L181) | `metal/memory/mmu/riscv64/internal/owned/external_view` |
| G15 | [`check_publication`](../../server/tests/metal/memory/mmu/internal/recovery_publish.rs#L463) | `metal/memory/mmu/internal/recovery_publish` |
| G16 | [`exercise`](../../server/tests/metal/memory/mmu/internal/shared_recovery.rs#L221) | `metal/memory/mmu/internal/shared_recovery` |
| G17 | [`check_user_publication`](../../server/tests/metal/memory/mmu/internal/recovery_publish.rs#L336) | `metal/memory/mmu/internal/recovery_publish` |
| G18 | [`check_cancelled_wait`](../../server/tests/metal/memory/mmu/internal/ram_pager.rs#L412) | `metal/memory/mmu/internal/ram_pager` |
