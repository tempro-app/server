//! The public booking API against real databases. Every scenario is written
//! once and runs on SQLite and PostgreSQL; every response is checked against
//! `api/openapi.yaml` by the harness.

#![allow(clippy::expect_used, clippy::panic, clippy::unwrap_used)]

#[path = "../common/mod.rs"]
mod common;

mod booking;
mod catalogue;
mod contract;
mod emails;
mod failures;
mod manage;
mod pages;
mod qr;
mod rate_limit;
mod requests;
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
    failures::a_panic_is_an_answer_and_reveals_nothing,
    failures::a_busy_pool_is_not_an_outage,
    failures::a_closed_database_reveals_nothing,
}
