//! The task boundary now exists entirely inside Keebye. Do not start a live
//! agent, send text to a service, or inspect a user's projects in these tests.
use keebye_lib::factory_tasks::{admit_work, validate_task_text};

#[test]
fn task_payloads_are_bounded_in_characters_and_cannot_be_empty() {
    for invalid in ["", "  ", "\n\t", "test\0extra", &"🚀".repeat(4_001)] {
        assert!(validate_task_text(invalid).is_err());
    }
    assert!(validate_task_text(&"Ț".repeat(4_000)).is_ok());
    assert!(validate_task_text("Check this branch.\nRun the test suite.").is_ok());
}

#[test]
fn only_the_opted_in_dashboard_on_an_eligible_plan_may_start_a_job() {
    for caller in ["settings", "onboarding", "history", "pill", "Settings", ""] {
        for enabled in [true, false] {
            for eligible in [true, false] {
                assert_eq!(
                    admit_work(caller, enabled, eligible).is_ok(),
                    caller == "settings" && enabled && eligible
                );
            }
        }
    }
}
