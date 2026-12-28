# Which test covers which invariant

Made from the names of the tests by `UPDATE_GOLDEN=1 cargo nextest run -p caudalis-sim --test coverage`, which
keeps the lines that begin with `Missing:`. The same test fails when this file is not up to date. `docs/audit.md`
says how much each test is worth.

Beside these, every run of the simulator, whatever its test is called, checks INV-01, 02, 04 to 07, 09 to 16,
18, 19, 21 to 25 and 31 to 33 against the history of that run. `crates/sim/tests/checkers.rs` tests the checkers.

## INV-01

At most one node holds the control lease for a scope at any time.

In one crate:

- `demo` inv_01_an_operator_goes_on_when_the_node_in_control_is_off
- `fp-agent` inv_01_an_epoch_that_could_not_be_saved_is_not_remembered
- `lease` inv_01_02_04_one_authority_at_a_time
- `node` inv_01_a_plugin_reaches_only_its_own_lease
- `plugin-sdk` inv_01_02_04_one_integration_at_a_time

Against real servers:

- `integration` inv_01_02_04_never_two_holders
- `integration` inv_01_04_etcd_answers_as_the_model_does
- `integration` inv_01_04_one_integration_is_active
- `integration` inv_01_a_lab_node_never_holds_the_lease_of_a_production_network
- `integration` inv_01_etcd_answers_only_whom_it_trusts

## INV-02

A node that cannot renew its lease stops transmitting commands before any other node can acquire it.

In one crate:

- `core` inv_02_19_losing_control_ends_the_wait_for_answers
- `core` inv_02_nothing_is_issued_without_a_valid_lease
- `host` inv_02_a_clock_that_failed_once_never_goes_back
- `host` inv_02_a_message_past_its_time_is_not_sent
- `lease` inv_01_02_04_one_authority_at_a_time
- `lease` inv_02_fence_comes_before_the_lease_can_run_out
- `lease` inv_02_the_fence_counts_from_sending_not_from_the_reply
- `plugin-sdk` inv_01_02_04_one_integration_at_a_time

In simulation:

- `sim` inv_02_08_a_probe_goes_through_both_sites_and_changes_nothing
- `sim` inv_02_a_frozen_holder_commands_nothing_when_it_wakes
- `sim` inv_02_an_isolated_holder_stops_before_the_next_starts
- `sim` inv_02_setting_the_clock_does_not_move_the_fence

Against real servers:

- `integration` inv_01_02_04_never_two_holders
- `integration` inv_02_a_command_that_was_held_up_is_not_sent

## INV-03

Every command carries an epoch, a per-device sequence number, an expiry and a source class.

In one crate:

- `core` inv_03_stamps_every_required_field
- `fp-agent` inv_03_incomplete_command_is_refused
- `gateway` inv_03_incomplete_command_goes_no_further
- `proto` inv_03_zero_is_a_value_and_absence_is_not

In simulation:

- `sim` inv_03_incomplete_command_never_reaches_a_field_processor

## INV-04

Every lease takeover increments the epoch.

In one crate:

- `lease` inv_01_02_04_one_authority_at_a_time
- `lease` inv_04_a_node_on_standby_remembers_the_epochs_of_others
- `lease` inv_04_a_node_remembers_the_epoch_for_the_store
- `lease` inv_04_each_tenure_has_a_higher_epoch
- `lease` inv_04_the_epoch_is_above_all_that_the_node_knows_of
- `node` inv_04_the_epoch_of_a_plugin_is_above_all_that_the_node_knows_of
- `plugin-sdk` inv_01_02_04_one_integration_at_a_time

In simulation:

- `sim` inv_04_05_an_epoch_without_events_is_not_given_out_again
- `sim` inv_04_05_the_epoch_goes_on_after_the_loss_of_the_store
- `sim` inv_04_epochs_increase_over_repeated_takeovers

Against real servers:

- `integration` inv_01_02_04_never_two_holders
- `integration` inv_01_04_etcd_answers_as_the_model_does
- `integration` inv_01_04_one_integration_is_active
- `integration` inv_04_the_epoch_goes_on_after_a_total_loss

## INV-05

A command with an epoch lower than the highest epoch seen is rejected.

In one crate:

- `core` inv_05_19_a_cabinet_that_has_seen_a_higher_epoch_is_told_of_once
- `core` inv_05_a_new_controller_waits_as_long_again
- `core` inv_05_nothing_is_given_away_before_every_earlier_right_has_run_out
- `core` inv_05_what_a_field_processor_said_before_it_stopped_frees_nothing
- `fp-agent` inv_05_06_07_09_match_the_reference
- `fp-agent` inv_05_an_epoch_that_could_not_be_saved_is_not_answered_as_seen
- `fp-agent` inv_05_an_expired_command_still_raises_the_epoch
- `fp-agent` inv_05_lower_epoch_is_refused_for_every_device
- `fp-agent` inv_05_no_late_answer_brings_a_right_back
- `fp-agent` inv_05_only_the_newest_controller_counts

In simulation:

- `sim` inv_04_05_an_epoch_without_events_is_not_given_out_again
- `sim` inv_04_05_the_epoch_goes_on_after_the_loss_of_the_store
- `sim` inv_05_06_nobody_shares_a_sign_whatever_breaks
- `sim` inv_05_09_old_epoch_loses_to_the_new_one
- `sim` inv_05_a_takeover_in_the_middle_of_a_failover_gives_no_device_to_two

Against real servers:

- `integration` inv_05_21_a_field_processor_speaks_only_for_its_own_signs
- `integration` inv_05_21_each_user_of_the_bus_has_its_own_rights
- `integration` inv_05_a_user_who_is_taken_out_is_out

## INV-06

Within an epoch, a command whose sequence number is at or below the last applied for that device is not applied. A duplicate is acknowledged as already applied.

In one crate:

- `fp-agent` inv_05_06_07_09_match_the_reference
- `fp-agent` inv_06_a_device_goes_on_where_it_was_and_older_commands_come_too_late
- `fp-agent` inv_06_duplicate_and_stale_sequences
- `fp-agent` inv_06_sequence_restarts_in_a_new_epoch

In simulation:

- `sim` inv_05_06_nobody_shares_a_sign_whatever_breaks

Against real servers:

- `integration` inv_06_08_a_sign_on_the_network_goes_to_another_field_processor_and_back

## INV-07

A command past its expiry is rejected. Commands are valid for 10 seconds by default *(config)*.

In one crate:

- `fp-agent` inv_05_06_07_09_match_the_reference
- `fp-agent` inv_07_expiry_boundary
- `fp-agent` inv_07_tolerance_moves_the_boundary
- `fp-manager` inv_07_a_late_order_does_nothing
- `fp-manager` inv_07_the_program_manages_a_real_machine

## INV-08

A valid command is accepted from either site's session.

In one crate:

- `core` inv_08_a_dead_device_is_not_passed_round_for_ever
- `core` inv_08_a_device_goes_on_to_one_that_reaches_it
- `core` inv_08_a_device_goes_only_where_it_can_be_driven
- `core` inv_08_a_device_is_not_taken_from_a_home_that_does_not_share_it
- `core` inv_08_signs_on_one_controller_move_together
- `core` inv_08_the_least_full_takes_a_device_and_nobody_gets_too_many
- `demo` inv_08_every_sign_on_the_network_finds_another_field_processor
- `fp-agent` inv_08_it_touches_nothing_that_it_has_no_right_to
- `gateway` inv_08_commands_go_to_whoever_has_the_device_now
- `plugin-sdk` inv_08_a_controller_is_left_alone_until_somebody_looks_after_a_sign_of_it
- `plugin-sdk` inv_08_a_driver_is_told_what_its_field_processor_looks_after

In simulation:

- `sim` inv_02_08_a_probe_goes_through_both_sites_and_changes_nothing
- `sim` inv_08_a_gateway_that_does_not_know_a_sign_refuses_nothing
- `sim` inv_08_a_sign_goes_to_a_field_processor_that_can_reach_it
- `sim` inv_08_commands_travel_through_both_sites
- `sim` inv_08_devices_are_shared_out_by_how_full_the_others_are

Against real servers:

- `integration` inv_06_08_a_sign_on_the_network_goes_to_another_field_processor_and_back

## INV-09

Commands applied at a field processor never interleave two epochs: once epoch N+1 is applied, nothing from epoch N is.

In one crate:

- `fp-agent` inv_05_06_07_09_match_the_reference

In simulation:

- `sim` inv_05_09_old_epoch_loses_to_the_new_one

## INV-10

A device output equals the value in its highest-priority occupied slot: local maintenance, then operator, then response plan, then algorithm, then local fallback.

In one crate:

- `fp-agent` inv_10_11_12_15_31_match_the_reference
- `fp-agent` inv_10_12_15_signs_slots_and_answers_agree
- `fp-agent` inv_10_12_what_the_sign_refuses_at_the_cabinet_changes_nothing
- `fp-agent` inv_10_15_somebody_at_the_cabinet_takes_a_sign_over
- `fp-agent` inv_10_a_correction_under_way_does_not_undo_a_command
- `fp-agent` inv_10_a_late_answer_to_a_correction_does_not_count_for_the_next_command
- `fp-agent` inv_10_a_sign_that_answers_late_is_not_brought_back
- `fp-agent` inv_10_a_status_behind_an_answer_undoes_nothing
- `fp-agent` inv_10_each_slot_gives_way_to_the_one_above
- `fp-agent` inv_10_every_sign_comes_to_show_what_the_agent_wants
- `fp-agent` inv_10_maintenance_stands_whatever_becomes_of_an_unsettled_command
- `fp-agent` inv_10_nothing_is_said_of_a_sign_that_is_not_so
- `fp-agent` inv_10_the_centre_does_not_take_it_back
- `fp-agent` inv_10_the_highest_occupied_slot_drives_the_sign
- `ntcip-dms` inv_10_33_every_face_is_shown_and_read_back
- `ntcip-dms` inv_10_a_bad_line_tells_no_lie
- `ntcip-dms` inv_10_a_message_from_somebody_else
- `ntcip-dms` inv_10_an_acknowledgement_is_not_a_display
- `rta-sign` inv_10_33_every_face_is_shown_and_read_back
- `rta-sign` inv_10_a_bad_line_tells_no_lie
- `rta-sign` inv_10_a_frame_without_an_answer_is_unknown
- `rta-sign` inv_10_an_acknowledgement_is_not_a_display
- `sample-sign` inv_10_15_a_driver_that_starts_late
- `sample-sign` inv_10_the_agent_does_not_undo_its_own_command

In simulation:

- `sim` inv_10_12_a_cabinet_that_missed_the_end_of_a_plan_is_told_again

## INV-11

With several speed or lane claims in the response plan slot, the most restrictive applies: closed, then a merge arrow, then the lowest speed, then open (ADR 0018).

In one crate:

- `fp-agent` inv_10_11_12_15_31_match_the_reference
- `fp-agent` inv_11_12_a_speed_never_opens_a_closed_lane
- `fp-agent` inv_11_31_arrival_order_does_not_matter

In simulation:

- `sim` inv_11_12_13_no_sign_goes_back_while_a_plan_is_changed
- `sim` inv_11_19_a_lost_cabinet_leaves_the_plan_before
- `sim` inv_11_19_the_next_holder_finds_both_plans

## INV-12

Removing a claim leaves exactly the value implied by the remaining claims and slots.

In one crate:

- `core` inv_12_a_device_in_hand_at_a_cabinet_stays_there
- `fp-agent` inv_10_11_12_15_31_match_the_reference
- `fp-agent` inv_10_12_15_signs_slots_and_answers_agree
- `fp-agent` inv_10_12_what_the_sign_refuses_at_the_cabinet_changes_nothing
- `fp-agent` inv_11_12_a_speed_never_opens_a_closed_lane
- `fp-agent` inv_12_14_a_command_is_not_blamed_for_what_the_cabinet_wants
- `fp-agent` inv_12_15_a_command_waits_for_a_driver_that_starts_late
- `fp-agent` inv_12_15_a_controller_that_starts_last_loses_no_command
- `fp-agent` inv_12_a_command_stays_in_doubt_until_the_disk_knows_how_it_ended
- `fp-agent` inv_12_a_failed_sign_acknowledges_nothing
- `fp-agent` inv_12_a_refusal_that_cannot_be_saved_stays_in_doubt
- `fp-agent` inv_12_a_refused_command_leaves_an_unsettled_one_as_it_was
- `fp-agent` inv_12_a_refused_maintenance_value_settles_nothing
- `fp-agent` inv_12_a_release_leaves_an_unsettled_command_as_it_was

In simulation:

- `sim` inv_10_12_a_cabinet_that_missed_the_end_of_a_plan_is_told_again
- `sim` inv_11_12_13_no_sign_goes_back_while_a_plan_is_changed
- `sim` inv_12_19_a_plan_on_the_descent_comes_and_goes
- `sim` inv_12_19_a_plan_on_the_superway_comes_and_goes
- `sim` inv_12_a_sign_in_local_maintenance_does_not_move

## INV-13

Once every active plan is fully acknowledged, speeds on consecutive lit signs in the direction of travel never drop by more than the maximum step, which is configured per corridor and defaults to 20 km/h. A blank sign is not counted as a speed.

In one crate:

- `control` inv_13_17_30_no_big_drop_goes_unnoticed
- `control` inv_13_20_the_one_beside_a_dark_sign_is_still_used
- `control` inv_13_30_queue_protection_gives_both_the_same
- `control` inv_13_33_a_blank_sign_does_not_end_a_taper
- `control` inv_13_33_a_gantry_with_a_dark_sign_is_no_step_for_a_later_plan
- `control` inv_13_33_no_drop_when_signs_come_back
- `control` inv_13_33_no_drop_with_zones_and_ramps_when_signs_come_back
- `control` inv_13_a_lane_without_a_sign_is_slowed_down_before_two_arrows
- `control` inv_13_a_plan_that_hides_a_limit_slows_traffic_down_instead
- `control` inv_13_a_ramp_follows_a_limit_that_begins_earlier
- `control` inv_13_a_road_that_is_not_too_steep_has_no_steep_step
- `control` inv_13_a_sign_set_by_hand_is_checked
- `control` inv_13_a_steep_drop_is_never_without_a_warning
- `control` inv_13_inv_17_traffic_leaves_before_a_closure
- `control` inv_13_inv_30_nobody_is_stopped_before_an_exit
- `control` inv_13_inv_30_steps_follow_the_lanes
- `control` inv_13_limits_never_drop_by_more_than_the_step
- `control` inv_13_no_drop_beyond_the_maximum_step
- `control` inv_13_no_drop_on_a_road_with_zones_and_ramps
- `control` inv_13_no_lane_has_a_steep_drop
- `control` inv_13_the_limit_at_the_incident_and_where_it_begins
- `control` inv_13_two_signs_at_one_place_are_one_step
- `core` inv_13_14_an_alarm_when_a_sign_stops_following_its_plan
- `core` inv_13_33_a_plan_lights_a_blank_sign_where_its_taper_ends
- `core` inv_13_a_proposal_goes_out_of_date_when_a_skipped_sign_returns
- `noded` inv_13_a_plan_everywhere_keeps_to_the_limits
- `noded` inv_13_no_plan_shows_more_than_the_published_limit

In simulation:

- `sim` inv_11_12_13_no_sign_goes_back_while_a_plan_is_changed
- `sim` inv_13_19_an_alarm_when_a_cabinet_has_dropped_its_part_of_a_plan
- `sim` inv_13_33_a_skipped_sign_that_returns_is_blank_until_the_plan_ends
- `sim` inv_13_overlapping_plans_never_drop_the_limit_too_fast

## INV-14

A controller rejection, such as a blocked permissive frame, is reported against the plan ID and the plan is shown as partially applied.

In one crate:

- `api` inv_14_a_refused_override_is_an_alarm
- `cli` inv_14_19_every_alarm_is_explained
- `core` inv_13_14_an_alarm_when_a_sign_stops_following_its_plan
- `core` inv_14_19_every_kind_of_alarm_is_counted
- `core` inv_14_a_refusal_that_comes_later_is_reported_against_the_plan
- `core` inv_14_a_rejection_is_reported_against_the_plan
- `core` inv_14_a_rejection_without_a_plan_id_still_counts
- `core` inv_14_a_sign_that_stops_following_a_plan_of_an_earlier_tenure
- `fp-agent` inv_12_14_a_command_is_not_blamed_for_what_the_cabinet_wants
- `fp-agent` inv_14_a_claim_that_was_hidden_is_reported_when_it_is_refused
- `fp-agent` inv_14_a_refused_frame_is_reported_against_its_plan_and_leaves_no_claim
- `ntcip-dms` inv_14_a_refusal_has_a_reason
- `ntcip-dms` inv_14_the_sign_refuses_a_text
- `rta-sign` inv_14_a_refusal_has_a_reason
- `sample-sign` inv_14_15_33_a_driver_in_a_process_of_its_own
- `sample-sign` inv_14_an_answer_of_another_driver_does_not_count

In simulation:

- `sim` inv_14_a_blocked_frame_is_reported_against_the_plan
- `sim` inv_14_a_plan_hidden_by_an_operator_and_then_refused
- `sim` inv_14_a_refused_override_is_an_alarm

## INV-15

A field processor restart never changes what a device displays. Active claims are restored from disk.

In one crate:

- `fp-agent` inv_10_11_12_15_31_match_the_reference
- `fp-agent` inv_10_12_15_signs_slots_and_answers_agree
- `fp-agent` inv_10_15_somebody_at_the_cabinet_takes_a_sign_over
- `fp-agent` inv_12_15_a_command_waits_for_a_driver_that_starts_late
- `fp-agent` inv_12_15_a_controller_that_starts_last_loses_no_command
- `fp-agent` inv_15_29_an_upgrade_from_a_release_without_slots_changes_no_sign
- `fp-agent` inv_15_a_driver_that_comes_late_is_told_what_was_saved
- `fp-agent` inv_15_a_restart_leaves_time_to_find_a_site
- `fp-agent` inv_15_a_restart_touches_nothing_until_the_right_is_there_again
- `fp-agent` inv_15_a_restarted_driver_is_told_only_what_is_not_so
- `fp-agent` inv_15_a_saved_value_refused_at_the_restart_is_asked_for_again
- `fp-agent` inv_15_restart_changes_no_display_and_keeps_the_fence
- `fp-agent` inv_15_what_cannot_be_saved_is_not_taken
- `ntcip-dms` inv_15_a_start_changes_no_display
- `rta-sign` inv_15_a_start_changes_no_display
- `sample-sign` inv_10_15_a_driver_that_starts_late
- `sample-sign` inv_14_15_33_a_driver_in_a_process_of_its_own

In simulation:

- `sim` inv_15_16_restarts_do_not_stop_the_clock
- `sim` inv_15_a_restart_from_the_interface_changes_no_sign
- `sim` inv_15_a_restart_in_the_middle_of_a_plan
- `sim` inv_15_neither_a_restart_nor_a_takeover_moves_or_changes_anything
- `sim` inv_15_restart_changes_no_display

Against real servers:

- `integration` inv_15_16_24_what_is_on_disk_survives
- `integration` inv_15_18_the_road_changes_one_site_after_the_other
- `integration` inv_15_26_the_lab_plays_outages

## INV-16

With both sites unreachable, the field processor moves the algorithm slot to local fallback after its timeout *(config)*. It holds operator and plan claims for the claim hold time *(config)*, then clears them and blanks each device.

In one crate:

- `fp-agent` inv_16_33_signs_are_blank_after_the_hold_until_a_site_knows_better
- `fp-agent` inv_16_33_two_holds_that_end_together_blank_the_sign_at_once
- `fp-agent` inv_16_a_site_that_returns_in_time_changes_nothing
- `fp-agent` inv_16_an_agent_that_stops_again_and_again_gives_up_all_the_same
- `fp-agent` inv_16_an_unsettled_command_is_given_up_with_the_rest
- `fp-agent` inv_16_expiry_is_saved_as_soon_as_the_disk_works
- `fp-agent` inv_16_giving_up_is_reported_as_soon_as_a_site_is_back
- `fp-agent` inv_16_loss_of_both_sites
- `fp-agent` inv_16_one_outage_does_not_count_for_the_next
- `fp-agent` inv_16_the_right_runs_out_even_if_nobody_looked_at_the_clock
- `plugin-sdk` inv_16_a_driver_leaves_everything_when_its_field_processor_is_silent

In simulation:

- `sim` inv_15_16_restarts_do_not_stop_the_clock
- `sim` inv_16_33_a_cabinet_that_was_alone_for_too_long_is_blank_until_the_plan_ends
- `sim` inv_16_33_everything_is_held_for_a_minute
- `sim` inv_16_a_field_processor_that_is_cut_off_leaves_its_signs_to_another
- `sim` inv_16_both_sites_unreachable
- `sim` inv_16_signs_go_blank_with_both_sites_lost_and_come_back_with_them

Against real servers:

- `integration` inv_15_16_24_what_is_on_disk_survives

## INV-17

Plan computation is a pure function of the event, the road model version, the active plans and device availability. The same inputs give the same output.

In one crate:

- `control` inv_13_17_30_no_big_drop_goes_unnoticed
- `control` inv_17_30_two_replays_are_identical
- `control` inv_17_30_two_replays_on_a_road_with_ramps
- `control` inv_17_30_two_replays_over_lanes
- `control` inv_17_golden_all_lanes_blocked_near_the_start
- `control` inv_17_golden_dark_signs
- `control` inv_17_golden_middle_lane_blocked
- `control` inv_17_golden_right_lane_blocked
- `noded` inv_17_golden_adelaide_collision_on_the_southern_expressway
- `noded` inv_17_golden_adelaide_collision_on_the_superway
- `noded` inv_17_golden_adelaide_northern_connector_closed
- `noded` inv_17_golden_sef_all_lanes_blocked_before_the_toll_gate
- `noded` inv_17_golden_sef_breakdown_in_the_heysen_tunnel
- `noded` inv_17_golden_sef_collision_after_the_crafers_ramp
- `noded` inv_17_golden_sef_collision_on_the_descent
- `noded` inv_17_golden_sef_congestion_after_the_mount_osmond_interchange
- `noded` inv_17_golden_sef_road_closed_after_stirling
- `noded` inv_17_golden_sef_road_closed_on_the_descent
- `noded` inv_17_golden_sef_roadworks_between_stirling_and_crafers

## INV-18

A confirmed plan contains explicit per-device values. No site recomputes after confirmation.

In one crate:

- `api` inv_18_32_a_hazard_closes_the_road
- `api` inv_18_32_only_what_was_confirmed_reaches_the_road
- `api` inv_18_a_plan_is_changed_before_and_after_it_is_set
- `api` inv_18_warnings_need_an_override_with_a_reason
- `core` inv_18_19_the_plan_before_goes_once_every_sign_has_the_new_one
- `core` inv_18_a_device_goes_home_when_nobody_wants_it_and_home_has_been_well
- `core` inv_18_an_administrator_moves_a_device_at_once_and_it_stays
- `core` inv_18_what_was_confirmed_is_what_is_sent
- `core` inv_18_what_was_set_by_hand_is_sent
- `demo` inv_18_32_somebody_tries_the_demonstration
- `demo` inv_18_a_group_is_changed_and_no_plan
- `gateway` inv_18_the_way_to_a_sign_is_kept
- `noded` inv_18_signs_can_be_reached_after_they_are_gone

In simulation:

- `sim` inv_18_19_a_plan_leaves_at_once_and_is_never_recomputed
- `sim` inv_18_a_plan_outlives_the_road_it_was_made_for
- `sim` inv_18_an_administrator_moves_signs_with_a_plan_on_them
- `sim` inv_18_devices_go_home_once_no_plan_is_on_them

Against real servers:

- `integration` inv_15_18_the_road_changes_one_site_after_the_other
- `integration` inv_18_26_the_history_tells_what_happened

## INV-19

All commands of a plan are dispatched together. A plan not fully acknowledged within the plan timeout *(config)* raises an alarm naming the signs that have not confirmed.

In one crate:

- `cli` inv_14_19_every_alarm_is_explained
- `core` inv_02_19_losing_control_ends_the_wait_for_answers
- `core` inv_05_19_a_cabinet_that_has_seen_a_higher_epoch_is_told_of_once
- `core` inv_14_19_every_kind_of_alarm_is_counted
- `core` inv_18_19_the_plan_before_goes_once_every_sign_has_the_new_one
- `core` inv_19_21_a_plan_cleared_only_in_part_stays_in_force_and_raises_an_alarm
- `core` inv_19_a_clear_that_nobody_acknowledges
- `core` inv_19_a_late_question_does_not_shut_out_the_present_start
- `core` inv_19_a_plan_is_not_dropped_without_a_word
- `core` inv_19_losing_control_leaves_both
- `core` inv_19_nothing_is_concluded_from_what_a_restart_would_undo
- `core` inv_19_the_alarm_names_the_signs_that_are_missing
- `core` inv_19_the_plan_before_stays_if_a_sign_does_not_confirm

In simulation:

- `sim` inv_11_19_a_lost_cabinet_leaves_the_plan_before
- `sim` inv_11_19_the_next_holder_finds_both_plans
- `sim` inv_12_19_a_plan_on_the_descent_comes_and_goes
- `sim` inv_12_19_a_plan_on_the_superway_comes_and_goes
- `sim` inv_13_19_an_alarm_when_a_cabinet_has_dropped_its_part_of_a_plan
- `sim` inv_18_19_a_plan_leaves_at_once_and_is_never_recomputed
- `sim` inv_19_a_plan_stays_on_the_signs_of_a_field_processor_that_is_off
- `sim` inv_19_a_plan_that_lacks_a_sign_is_an_alarm_with_its_place
- `sim` inv_19_the_alarm_names_every_sign_that_has_not_confirmed

Against real servers:

- `integration` inv_19_the_metrics_tell_what_happens

## INV-20

A proposal that would conflict with an active plan, such as opposing merge arrows, is flagged at compute time.

In one crate:

- `api` inv_20_conflicts_have_to_be_accepted
- `control` inv_13_20_the_one_beside_a_dark_sign_is_still_used
- `control` inv_20_a_dark_message_sign_is_passed_over
- `control` inv_20_an_arrow_under_a_closed_sign_is_no_conflict
- `control` inv_20_golden_arrow_into_closed_lane
- `control` inv_20_golden_opposing_arrows
- `control` inv_20_the_older_plan_may_hold_the_arrow
- `control` inv_20_the_plan_before_counts_while_it_is_there
- `core` inv_20_a_proposal_goes_out_of_date_when_more_of_a_plan_comes_to_light

## INV-21

Live device state at a site is derived only from field processor reports.

In one crate:

- `core` inv_19_21_a_plan_cleared_only_in_part_stays_in_force_and_raises_an_alarm
- `core` inv_21_a_field_processor_without_devices_is_still_known
- `core` inv_21_a_late_report_does_not_undo_a_newer_one
- `core` inv_21_a_very_late_report_is_still_late
- `core` inv_21_active_plans_come_from_the_claims_reported
- `core` inv_21_another_node_learns_the_plans_from_reports_and_can_clear_them
- `core` inv_21_late_reports_do_not_undo_newer_ones
- `core` inv_21_starts_are_in_the_order_of_their_clock
- `fp-agent` inv_21_every_report_can_be_told_from_an_older_one
- `fp-agent` inv_21_reports_say_what_is_shown_and_why

In simulation:

- `sim` inv_21_a_node_hears_of_signs_that_its_neighbour_does_not_know
- `sim` inv_21_a_silent_field_processor_is_one_alarm_until_it_is_back_and_seen
- `sim` inv_21_loops_tell_of_congestion_and_of_their_own_failure
- `sim` inv_21_operators_are_told_of_devices_that_nobody_can_take
- `sim` inv_21_the_next_holder_knows_the_plan_from_the_road

Against real servers:

- `integration` inv_05_21_a_field_processor_speaks_only_for_its_own_signs
- `integration` inv_05_21_each_user_of_the_bus_has_its_own_rights

## INV-22

A deleted operator entity never reappears after replication or reconciliation.

In one crate:

- `core` inv_22_23_the_order_of_events_does_not_matter
- `core` inv_22_a_cleared_plan_still_on_the_road_raises_an_alarm_and_stays_deleted
- `core` inv_22_a_closed_incident_stays_closed
- `core` inv_22_a_deletion_survives_a_later_edit_from_the_other_side
- `core` inv_22_no_plan_for_an_incident_closed_elsewhere

In simulation:

- `sim` inv_22_a_closed_incident_does_not_come_back_after_a_partition
- `sim` inv_22_the_log_follows_the_road_after_a_site_is_lost
- `sim` inv_22_the_next_site_knows_what_the_lost_site_wanted

## INV-23

Once replication has quiesced, the standby's projection equals the active site's.

In one crate:

- `core` inv_22_23_the_order_of_events_does_not_matter
- `core` inv_23_a_damaged_projection_is_repaired_with_an_alarm
- `core` inv_23_nothing_is_compared_while_an_event_waits

In simulation:

- `sim` inv_23_29_events_are_passed_on_as_they_are
- `sim` inv_23_a_damaged_projection_is_repaired

## INV-24

A returning node does not compete for the lease or accept operator sessions until it has caught up.

In one crate:

- `api` inv_24_a_node_that_hangs_serves_nobody
- `api` inv_24_a_node_that_is_not_ready_serves_nobody
- `core` inv_24_a_large_backlog_comes_in_small_messages
- `core` inv_24_a_node_that_falls_behind_is_not_ready
- `core` inv_24_a_node_that_is_not_ready_serves_no_operator
- `core` inv_24_a_node_waits_for_events_it_was_told_of
- `core` inv_24_a_returning_node_is_ready_only_when_it_has_everything
- `core` inv_24_a_site_heard_again_after_a_long_silence_is_asked_first
- `lease` inv_24_a_node_that_may_not_acquire_only_reads_but_keeps_what_it_has

In simulation:

- `sim` inv_24_a_node_alone_starts_after_ten_seconds
- `sim` inv_24_a_node_that_cannot_save_does_not_take_over
- `sim` inv_24_a_returning_node_catches_up_first
- `sim` inv_24_nobody_in_control_is_critical

Against real servers:

- `integration` inv_15_16_24_what_is_on_disk_survives

## INV-25

A malformed event cannot crash-loop a consumer. It is dead-lettered after a fixed number of attempts *(config)*.

In one crate:

- `core` inv_25_a_malformed_event_is_set_aside_everywhere
- `core` inv_25_an_event_that_kills_the_process_is_given_up_on
- `core` inv_25_nothing_is_tried_that_cannot_be_counted
- `core` inv_25_the_repair_does_not_bring_back_what_was_set_aside
- `proto` inv_25_incomplete_events_are_refused

In simulation:

- `sim` inv_25_a_malformed_event_is_set_aside
- `sim` inv_25_an_event_that_kills_only_the_standby
- `sim` inv_25_an_event_that_kills_the_process

## INV-26

Any single failure of a node, a site, the witness or the inter-site link interrupts control for no more than 5 seconds.

Missing: real machines. The interruptions are measured in simulation and in Docker.

In simulation:

- `sim` inv_26_27_every_scenario_ends_as_it_should
- `sim` inv_26_probes_miss_no_more_than_five_seconds

Against real servers:

- `integration` inv_15_26_the_lab_plays_outages
- `integration` inv_18_26_the_history_tells_what_happened
- `integration` inv_26_active_node_bus_loss
- `integration` inv_26_active_node_freeze
- `integration` inv_26_active_node_loss
- `integration` inv_26_active_site_isolated
- `integration` inv_26_active_site_loss
- `integration` inv_26_an_operator_goes_on_when_the_active_node_is_lost
- `integration` inv_26_standby_site_loss

## INV-27

Loss of the witness alone, or of the inter-site link alone, does not change the lease holder.

In simulation:

- `sim` inv_26_27_every_scenario_ends_as_it_should

Against real servers:

- `integration` inv_27_losses_that_change_nothing

## INV-28

A planned handover completes in under 1 second.

In one crate:

- `cli` inv_28_a_handover_that_is_called_off_is_told
- `cli` inv_28_control_goes_and_people_hear_of_it
- `lease` inv_28_a_released_lease_goes_to_the_chosen_site_at_once

In simulation:

- `sim` inv_28_a_hundred_planned_handovers
- `sim` inv_28_no_handover_to_a_site_that_is_gone_or_behind
- `sim` inv_28_the_new_holder_knows_everything_at_once

Against real servers:

- `integration` inv_28_30_a_release_that_differs_needs_an_override
- `integration` inv_28_30_an_upgrade_goes_from_one_site_to_the_other
- `integration` inv_28_handover_called_off
- `integration` inv_28_planned_handover

## INV-29

A core at version N interoperates with a field processor at N-1 and with a peer site at N-1.

Missing: the binaries of a previous release, as there is none. Messages are cut down to an earlier schema instead (004 A16).

In one crate:

- `core` inv_29_33_a_refusal_of_blank_is_not_asked_for_again_all_the_time
- `core` inv_29_an_unknown_kind_of_event_is_kept_whole
- `core` inv_29_the_way_back_is_open
- `fp-agent` inv_15_29_an_upgrade_from_a_release_without_slots_changes_no_sign
- `fp-agent` inv_29_33_a_site_of_the_previous_release_leaves_no_sign_blank
- `proto` inv_29_the_comparison_notices_every_kind_of_break
- `proto` inv_29_the_schema_keeps_everything_the_previous_release_uses

In simulation:

- `sim` inv_23_29_events_are_passed_on_as_they_are
- `sim` inv_29_every_mix_of_releases_works_together
- `sim` inv_29_the_next_release_adds_fields_that_change_nothing
- `sim` inv_29_the_previous_release_sees_only_its_own_fields

## INV-30

Control algorithms read no wall clock, perform no I/O and iterate no unordered collection. The same event sequence gives byte-identical output.

In one crate:

- `cli` inv_30_a_newer_road_needs_the_gate_as_well
- `cli` inv_30_a_road_is_newer_if_it_was_assigned_later
- `cli` inv_30_nothing_newer_goes_through_a_gate_that_is_shut
- `control` inv_13_17_30_no_big_drop_goes_unnoticed
- `control` inv_13_30_queue_protection_gives_both_the_same
- `control` inv_17_30_two_replays_are_identical
- `control` inv_17_30_two_replays_on_a_road_with_ramps
- `control` inv_17_30_two_replays_over_lanes
- `control` inv_30_golden_queue
- `control` inv_30_same_rounds_same_bytes
- `control` inv_30_the_behaviour_is_that_of_the_last_release
- `control` inv_30_the_same_events_give_the_same_bytes
- `core` inv_30_a_corridor_that_has_changed_asks_for_new_evidence
- `core` inv_30_a_corridor_that_is_the_same_is_compared_across_versions
- `core` inv_30_a_new_corridor_opens_the_gate_as_well
- `core` inv_30_another_release_closes_the_gate_for_good
- `core` inv_30_the_gate_asks_every_node
- `core` inv_30_the_gate_opens_after_enough_rounds
- `core` inv_30_the_reasons_follow_the_rule

In simulation:

- `sim` inv_30_32_every_node_sees_the_queue_and_commands_nothing
- `sim` inv_30_a_node_refuses_what_the_gate_refuses
- `sim` inv_30_a_standby_with_another_answer_is_found_and_kept_out
- `sim` inv_30_a_takeover_changes_no_limit
- `sim` inv_30_the_gate_opens_for_a_new_version

Against real servers:

- `integration` inv_28_30_a_release_that_differs_needs_an_override
- `integration` inv_28_30_an_upgrade_goes_from_one_site_to_the_other
- `integration` inv_30_shadow_steps_are_compared

## INV-31

When several plans claim the same message sign, the text from the highest-priority plan is shown. A tie goes to the nearer incident.

In one crate:

- `fp-agent` inv_10_11_12_15_31_match_the_reference
- `fp-agent` inv_11_31_arrival_order_does_not_matter

## INV-32

An automatically detected incident produces a proposal only. No command reaches a device until an operator confirms.

In one crate:

- `api` inv_18_32_a_hazard_closes_the_road
- `api` inv_18_32_only_what_was_confirmed_reaches_the_road
- `core` inv_32_a_proposal_sends_nothing
- `demo` inv_18_32_somebody_tries_the_demonstration

In simulation:

- `sim` inv_30_32_every_node_sees_the_queue_and_commands_nothing
- `sim` inv_32_a_detection_alone_sends_nothing

## INV-33

A sign shows blank, and never its default, when the platform does not know what it should show: when a plan that skipped it is still active and it comes back, until a plan that knows it is confirmed or that plan ends; when the claim hold has ended; and when its field processor starts with no saved state, until a site gives it a value (ADR 0013).

In one crate:

- `control` inv_13_33_a_blank_sign_does_not_end_a_taper
- `control` inv_13_33_a_gantry_with_a_dark_sign_is_no_step_for_a_later_plan
- `control` inv_13_33_no_drop_when_signs_come_back
- `control` inv_13_33_no_drop_with_zones_and_ramps_when_signs_come_back
- `core` inv_13_33_a_plan_lights_a_blank_sign_where_its_taper_ends
- `core` inv_29_33_a_refusal_of_blank_is_not_asked_for_again_all_the_time
- `core` inv_33_a_sign_that_a_plan_skipped_is_blank_until_the_plan_ends
- `core` inv_33_a_sign_that_lost_its_part_of_a_plan_is_blank
- `core` inv_33_unknown_signs_show_defaults_once_the_log_has_been_compared
- `fp-agent` inv_16_33_signs_are_blank_after_the_hold_until_a_site_knows_better
- `fp-agent` inv_16_33_two_holds_that_end_together_blank_the_sign_at_once
- `fp-agent` inv_29_33_a_site_of_the_previous_release_leaves_no_sign_blank
- `fp-agent` inv_33_a_dark_sign_takes_blank_and_never_shows_its_default
- `fp-agent` inv_33_a_field_processor_with_nothing_saved_starts_blank
- `ntcip-dms` inv_10_33_every_face_is_shown_and_read_back
- `rta-sign` inv_10_33_every_face_is_shown_and_read_back
- `sample-sign` inv_14_15_33_a_driver_in_a_process_of_its_own

In simulation:

- `sim` inv_13_33_a_skipped_sign_that_returns_is_blank_until_the_plan_ends
- `sim` inv_16_33_a_cabinet_that_was_alone_for_too_long_is_blank_until_the_plan_ends
- `sim` inv_16_33_everything_is_held_for_a_minute
- `sim` inv_33_new_cabinets_are_blank_until_a_site_is_in_control
