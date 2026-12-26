//! The storage contract, run against real databases on both backends.
//!
//! Every scenario is written once, generic over the adapter, in the module of
//! its topic, and instantiated for SQLite and PostgreSQL by `contract_tests!`
//! at the bottom.

#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::type_complexity,
    clippy::unwrap_used
)]

#[path = "../support/mod.rs"]
mod support;

mod blocks;
mod booking;
mod business;
mod configuration;
mod customers;
mod days_off;
mod emails;
mod idempotency;
mod job_atomicity;
mod jobs;
mod lifecycle;
mod ownership;
mod ownership_notices;
mod ownership_races;
mod panel;
mod settings;
mod team;
mod tenants;

use support::{Fixture, at, range};
use tempro_core::{BlockId, BlockRequest, Rejection, StorageError};
use uuid::Uuid;

fn taken() -> StorageError {
    StorageError::Rejected(Rejection::Taken)
}

fn block(f: &Fixture, from: (i8, i8), to: (i8, i8)) -> BlockRequest {
    BlockRequest {
        tenant: f.tenant,
        staff: f.id(0),
        block: BlockId::new(Uuid::new_v4()),
        range: range(at(from.0, from.1), at(to.0, to.1)),
    }
}

macro_rules! contract_tests {
    ($($module:ident :: $name:ident),+ $(,)?) => {
        mod sqlite {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $name() {
                    let env = super::support::sqlite().await;
                    super::$module::$name(env.store.clone()).await;
                }
            )+
        }

        mod postgres {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $name() {
                    let Some(env) = super::support::postgres().await else { return };
                    super::$module::$name(env.store.clone()).await;
                }
            )+
        }
    };
}

contract_tests!(
    booking::hundred_concurrent_bookings_of_one_interval_store_one,
    booking::overlapping_bookings_on_different_grids_store_one,
    booking::concurrent_any_professional_bookings_never_overlap_per_professional,
    booking::any_professional_falls_through_to_the_next_candidate,
    booking::adjacent_bookings_do_not_conflict,
    booking::engine_rejections_pass_through_without_storing_anything,
    booking::malformed_and_unknown_requests_fail_cleanly,
    lifecycle::cancel_frees_the_interval_and_is_idempotent,
    lifecycle::a_cancelled_appointment_cannot_be_restored,
    lifecycle::reschedule_updates_in_place_and_keeps_the_snapshot,
    lifecycle::a_failed_reschedule_leaves_the_original_intact,
    lifecycle::reschedule_rejects_cancelled_unknown_and_foreign_appointments,
    blocks::blocks_merge_overlapping_blocks_and_keep_adjacent_ones,
    blocks::blocking_over_an_active_appointment_lists_the_conflicts,
    blocks::concurrent_overlapping_blocks_end_up_merged,
    blocks::blocks_of_unknown_staff_are_not_found,
    blocks::agenda_loading_uses_interval_intersection,
    idempotency::an_idempotent_retry_returns_the_stored_response,
    idempotency::the_same_key_with_another_payload_is_a_client_error,
    idempotency::idempotency_keys_are_scoped_by_tenant_operation_and_caller,
    idempotency::an_expired_key_is_reclaimed_and_never_replays_its_stale_response,
    idempotency::concurrent_duplicates_receive_the_stored_response,
    idempotency::a_failed_command_releases_its_idempotency_claim,
    idempotency::the_stored_response_holds_identifiers_and_times_only,
    tenants::a_stale_configuration_version_is_rejected,
    tenants::the_same_staff_id_in_two_tenants_never_conflicts,
    tenants::no_command_reads_or_writes_across_tenants,
    business::the_configuration_round_trips,
    business::the_chosen_emails_round_trip,
    business::unconfigured_tenants_and_staff_are_not_public,
    business::every_write_bumps_the_affected_professionals,
    business::a_failed_write_changes_nothing,
    business::a_slug_has_one_owner_and_never_changes,
    business::a_configuration_change_makes_a_booking_stale,
    business::the_configuration_is_read_at_one_instant,
    business::agendas_are_loaded_in_the_order_asked,
    configuration::every_change_is_stored,
    configuration::every_write_counts_the_version_up,
    configuration::a_change_based_on_another_version_writes_nothing,
    configuration::of_the_changes_based_on_one_version_exactly_one_wins,
    configuration::unknown_ids_are_refused_and_nothing_is_written,
    configuration::adding_what_exists_is_refused,
    configuration::a_business_without_settings_has_no_configuration,
    configuration::a_change_bumps_only_the_professionals_it_affects,
    configuration::limits_are_checked_before_anything_is_written,
    configuration::data_beyond_the_limits_loads_and_is_brought_within_them_by_an_edit,
    configuration::a_full_business_takes_no_more,
    days_off::nothing_is_booked_on_a_day_off,
    days_off::a_day_off_counts_the_appointments_that_stay_on_it,
    days_off::the_days_are_those_of_the_time_zone_of_the_business,
    days_off::days_off_round_trip_and_the_public_side_gets_no_reason,
    days_off::days_off_that_ended_are_removed_by_the_next_one,
    days_off::a_business_has_a_limited_number_of_days_off,
    days_off::no_booking_slips_past_a_new_day_off,
    days_off::blocks_and_days_off_live_side_by_side,
    customers::the_booking_row_and_the_appointment_are_stored_together,
    customers::a_failed_booking_row_rolls_back_the_appointment,
    customers::one_phone_holds_a_limited_number_of_future_bookings,
    customers::an_unbookable_start_does_not_reveal_the_phone_limit,
    customers::the_phone_limit_holds_across_professionals_under_concurrency,
    customers::staff_and_phone_locks_never_deadlock,
    customers::customers_need_the_minimum_notice,
    customers::cancelling_twice_succeeds_whatever_the_notice,
    customers::a_manage_token_only_works_in_its_tenant_and_follows_the_booking,
    customers::a_replay_survives_a_new_configuration_and_a_past_slot,
    customers::a_replay_needs_the_same_payload_and_a_live_key,
    jobs::a_job_survives_a_restart_and_is_deleted_when_done,
    jobs::a_held_job_is_claimed_again_only_once_its_lease_expired,
    jobs::a_worker_that_lost_its_lease_cannot_settle_the_job,
    jobs::a_failed_attempt_waits_and_then_succeeds,
    jobs::a_job_that_never_reports_back_ends_as_failed,
    jobs::a_job_given_up_is_kept_and_never_claimed_again,
    jobs::only_due_jobs_of_known_kinds_are_claimed_oldest_first,
    jobs::concurrent_workers_take_each_job_once,
    jobs::a_refused_batch_stores_no_job,
    jobs::the_longest_names_and_times_can_be_stored,
    job_atomicity::every_command_stores_its_jobs_once,
    job_atomicity::a_command_that_fails_stores_no_job,
    job_atomicity::moving_to_the_same_start_stores_no_job,
    job_atomicity::a_job_that_cannot_be_stored_undoes_the_command,
    emails::every_token_of_a_booking_manages_it,
    emails::a_skipped_email_stores_no_token,
    emails::one_start_is_reminded_of_by_one_job,
    emails::simultaneous_reminders_make_one,
    emails::one_address_gets_a_limited_number_of_news,
    emails::cancellations_count_and_stop_at_the_limit,
    emails::whoever_was_let_through_may_always_try_again,
    emails::an_email_that_was_turned_off_is_not_sent,
    emails::a_reminder_follows_the_lead_of_the_business,
    emails::a_reminder_that_is_too_early_waits_for_its_time,
    emails::several_moves_end_in_one_reminder,
    emails::a_reminder_that_was_begun_is_finished,
    panel::a_code_opens_one_session_once,
    panel::signing_in_replaces_what_the_browser_had,
    panel::five_wrong_codes_close_a_request,
    panel::simultaneous_guesses_are_all_counted,
    panel::simultaneous_right_codes_open_one_session,
    panel::only_the_last_code_works,
    panel::no_code_is_written_when_it_would_not_work,
    panel::an_email_of_nobody_gets_the_same_answers,
    panel::simultaneous_requests_do_not_exceed_the_limit,
    panel::a_stranger_cannot_lock_a_member_out,
    panel::a_limited_request_leaves_the_last_code_alone,
    panel::a_session_lives_while_it_is_used_up_to_a_month,
    panel::signing_out_ends_one_session_or_all,
    panel::what_ended_is_removed_by_later_requests,
    panel::a_business_has_one_owner_and_each_email_once,
    panel::one_email_may_belong_to_several_businesses,
    panel::a_configured_business_sends_the_code,
    panel::signing_in_returns_what_the_session_opens,
    panel::signing_out_everywhere_closes_the_codes_too,
    panel::a_limited_request_cleans_too,
    panel::simultaneous_operations_do_not_block_each_other,
    panel::the_ten_newest_browsers_are_remembered,
    panel::the_browser_that_signs_in_is_always_remembered,
    panel::simultaneous_sign_ins_of_one_email_all_work,
    team::every_change_to_the_members_is_stored,
    team::the_operator_adds_members_in_turn_with_the_panel,
    team::without_settings_only_the_operator_adds_members,
    team::refused_changes_to_the_members_write_nothing,
    team::of_the_member_changes_based_on_one_version_one_wins,
    team::nobody_acts_with_a_role_they_no_longer_have,
    team::simultaneous_links_to_one_professional_make_one,
    team::a_full_team_takes_no_more,
    team::a_removed_member_keeps_a_session_that_opens_nothing,
    ownership::an_offer_changes_nothing_but_is_there_for_both,
    ownership::accepting_makes_the_recipient_the_only_owner,
    ownership::the_previous_owner_only_has_the_rights_that_are_left,
    ownership::a_refused_transfer_writes_nothing,
    ownership::either_of_the_two_closes_an_offer,
    ownership::an_offer_that_is_over_makes_room_for_another,
    ownership::the_recipient_may_change_role_meanwhile,
    ownership::the_operator_hands_over_at_once,
    ownership::a_full_business_changes_owner_when_the_previous_one_leaves,
    ownership::a_handover_that_fails_halfway_changes_nothing,
    ownership_notices::an_email_about_an_offer_needs_the_offer,
    ownership_notices::the_notices_of_a_transfer_reach_both_until_it_is_forgotten,
    ownership_notices::the_addresses_stay_while_a_notice_is_unfinished,
    ownership_notices::after_a_month_the_addresses_go_whatever_waits,
    ownership_notices::without_emails_no_address_is_kept,
    ownership_races::simultaneous_offers_make_one,
    ownership_races::an_offer_is_accepted_once,
    ownership_races::accepting_and_closing_at_once_do_one_of_them,
    ownership_races::accepting_and_removing_the_recipient_at_once_do_one_of_them,
    ownership_races::the_operator_wins_over_whoever_accepts_at_once,
    ownership::the_first_owner_is_added_and_not_handed_over,
    settings::the_settings_are_replaced_and_nothing_else,
    settings::only_a_change_of_the_policies_makes_bookings_start_again,
    settings::appointments_stay_whatever_the_new_policies,
    settings::refused_changes_to_the_settings_write_nothing,
    settings::who_lost_the_role_changes_no_settings,
    settings::settings_take_turns_with_every_other_change,
    settings::settings_beyond_the_limits_load_and_an_edit_brings_them_within,
    settings::a_longer_lead_still_sends_the_reminders_that_wait,
    settings::an_email_turned_off_in_the_panel_stops_those_that_wait,
);
