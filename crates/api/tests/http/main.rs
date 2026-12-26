//! The public booking API against real databases. Every scenario is written
//! once and runs on SQLite and PostgreSQL; every response is checked against
//! `api/openapi.yaml` by the harness.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "../common/mod.rs"]
mod common;

mod booking;
mod browser;
mod catalogue;
mod configuration;
mod configuration_access;
mod contract;
mod days_off;
mod emails;
mod failures;
mod manage;
mod ownership;
mod pages;
mod panel;
mod qr;
mod rate_limit;
mod requests;
mod settings;
mod team;
mod verification;

macro_rules! api_tests {
    ($($module:ident :: $name:ident),+ $(,)?) => {
        mod sqlite {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $name() {
                    let env = super::common::support::sqlite().await;
                    super::$module::$name(env.store.clone()).await;
                }
            )+
        }

        mod postgres {
            $(
                #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
                async fn $name() {
                    let Some(env) = super::common::support::postgres().await else { return };
                    super::$module::$name(env.store.clone()).await;
                }
            )+
        }
    };
}

api_tests! {
    catalogue::the_profile_lists_only_what_is_active_and_public,
    catalogue::openings_are_grouped_by_date_and_follow_the_agenda,
    catalogue::openings_can_be_limited_to_one_professional,
    catalogue::openings_follow_the_clock_changes,
    catalogue::unknown_businesses_services_and_staff_are_404,
    booking::a_booking_is_created_with_a_token,
    booking::without_a_choice_the_least_busy_professional_is_booked,
    booking::one_hundred_simultaneous_bookings_of_one_slot_make_one,
    booking::a_lost_slot_comes_with_fresh_openings,
    booking::a_start_that_was_never_offered_is_refused,
    booking::a_phone_holds_a_limited_number_of_bookings,
    booking::a_repeated_request_returns_the_same_booking_without_the_token,
    booking::simultaneous_repeated_requests_make_one_booking,
    booking::a_configuration_change_is_retried_a_bounded_number_of_times,
    manage::a_token_views_moves_and_cancels_its_booking,
    manage::every_wrong_token_gets_the_same_answer,
    manage::a_token_expires_a_week_after_the_appointment,
    manage::late_changes_are_refused,
    manage::a_cancelled_booking_cannot_be_moved,
    manage::a_booking_can_move_to_a_start_it_overlaps,
    manage::a_booking_cannot_move_to_a_professional_who_left,
    manage::repeated_changes_replay,
    requests::invalid_bodies_are_refused_in_one_shape,
    requests::invalid_queries_and_headers_are_refused,
    emails::every_change_leaves_its_emails_in_the_queue,
    emails::without_an_address_or_a_mail_server_nothing_is_queued,
    emails::a_repeated_request_queues_nothing_more,
    emails::a_close_appointment_has_no_reminder,
    emails::only_the_emails_of_the_business_are_queued,
    verification::a_booking_needs_a_verified_token,
    verification::a_repeated_request_needs_no_new_token,
    verification::simultaneous_repeated_requests_with_one_token_make_one_booking,
    verification::a_request_that_lost_its_token_to_its_twin_replays,
    panel::a_member_signs_in_and_out,
    panel::signing_in_always_makes_a_new_session,
    panel::signing_out_everywhere_ends_every_session,
    panel::an_email_of_nobody_looks_like_that_of_a_member,
    panel::a_known_browser_gets_a_code_when_others_do_not,
    panel::the_wait_for_another_code_is_rounded_up,
    panel::signing_in_reads_nothing_after_the_commit,
    panel::a_session_ends_on_its_own,
    panel::memberships_are_read_on_every_request,
    panel::another_site_cannot_use_the_cookies,
    panel::invalid_bodies_of_the_panel_are_refused,
    panel::without_a_mail_server_nobody_can_ask_for_a_code,
    panel::the_panel_shares_the_limit_of_each_address,
    panel::every_request_for_a_code_takes_as_long,
    panel::a_local_server_without_tls_uses_plain_cookies,
    configuration::the_owner_sees_the_whole_configuration,
    configuration::services_are_added_replaced_and_deactivated,
    configuration::professionals_are_added_replaced_and_deactivated,
    configuration::the_hours_are_replaced_as_a_whole,
    configuration_access::only_who_manages_the_business_gets_in,
    configuration_access::ids_of_another_business_are_unknown,
    configuration::a_change_needs_the_version_it_is_based_on,
    configuration::of_two_simultaneous_changes_exactly_one_wins,
    configuration::invalid_changes_are_refused_with_their_reason,
    configuration::the_largest_professional_fits,
    configuration_access::other_sites_and_large_bodies_are_stopped,
    configuration_access::the_limit_of_each_address_covers_the_configuration,
    days_off::a_holiday_closes_the_business_until_it_is_removed,
    days_off::a_vacation_takes_only_that_professional_away,
    days_off::the_reason_never_leaves_the_panel,
    days_off::invalid_days_off_are_refused,
    days_off::days_off_that_ended_are_not_listed,
    days_off::bookings_and_a_day_off_at_the_same_time_agree,
    team::the_owner_manages_the_members,
    team::each_role_changes_only_whom_it_may,
    team::invalid_changes_to_the_members_are_refused_with_their_reason,
    team::members_and_professionals_of_another_business_are_unknown,
    team::of_two_owners_at_once_one_has_to_look_again,
    team::a_business_has_a_limited_number_of_members,
    team::a_change_of_role_takes_effect_at_once,
    team::a_removed_member_is_out_at_once_and_stays_in_the_other_business,
    ownership::the_owner_offers_and_the_member_accepts,
    ownership::an_owner_who_leaves_is_out_at_once,
    ownership::each_member_does_only_what_is_theirs,
    ownership::invalid_offers_are_refused_with_their_reason,
    ownership::offering_and_accepting_need_a_recent_sign_in,
    ownership::signing_in_again_is_recent_again,
    ownership::an_offer_is_over_after_a_week_or_without_its_member,
    ownership::strangers_and_other_sites_get_no_further_than_elsewhere,
    ownership::a_server_without_emails_transfers_in_silence,
    ownership::of_all_who_decide_at_once_one_does,
    settings::the_settings_are_replaced_as_a_whole,
    settings::an_admin_changes_the_settings_and_a_professional_does_not,
    settings::every_setting_has_to_be_there,
    settings::invalid_settings_are_refused_with_their_reason,
    settings::settings_beyond_the_limits_are_shown,
    settings::customers_book_by_the_new_policies_at_once,
    settings::the_emails_are_those_the_panel_chose,
    settings::a_server_that_sends_nothing_says_so_and_keeps_the_choice,
    failures::a_panic_is_an_answer_and_reveals_nothing,
    failures::a_busy_pool_is_not_an_outage,
    failures::a_closed_database_reveals_nothing,
}
