//! What Keebye says out loud when a coding task settles (the
//! `task_voice_alerts` setting).
//!
//! Only a run that ends on its own is announced: Running to Done, Needs you
//! or Failed. A cancelled task was stopped by the user, who needs no telling,
//! and a job that did not change says nothing. A finished task whose extra
//! review broke off is done, and the line says the review did not finish. It
//! also says when a local check still failed, as the card does. The line names
//! the task by its label, cut to [`LABEL_WORDS`] words. The agent's question
//! is never read aloud: it shows on the card, and speech could be picked up by
//! a microphone that is recording.

use crate::tasks::{JobState, Verification};

/// Most words of the label spoken.
pub const LABEL_WORDS: usize = 6;

/// The line to speak when a job moves from `before` to `after`, or `None`
/// when nothing should be said.
pub fn alert_line(
    before: JobState,
    after: JobState,
    review: Option<Verification>,
    label: &str,
) -> Option<String> {
    if before != JobState::Running {
        return None;
    }
    let label = spoken_label(label);
    let line = match after {
        JobState::Done if review == Some(Verification::Unfinished) => {
            format!("{label}: done. The extra review did not finish.")
        }
        JobState::Done if review == Some(Verification::ChecksFailed) => {
            format!("{label}: done. A local check still failed.")
        }
        JobState::Done => format!("{label}: done."),
        JobState::Failed => format!("{label} failed."),
        JobState::NeedsYou => format!("{label} needs you."),
        JobState::Queued | JobState::Running | JobState::Cancelled => return None,
    };
    Some(line)
}

/// What a task is called out loud: "Task in <project>" when the job has a
/// project (a cut label read aloud can end mid-phrase, "in calc dot"), else
/// its label.
pub fn spoken_name(project: Option<&str>, label: &str) -> String {
    match project.map(str::trim).filter(|p| !p.is_empty()) {
        Some(project) => format!("Task in {project}"),
        None => label.to_string(),
    }
}

/// The label as spoken: its first [`LABEL_WORDS`] words, without the
/// ellipsis a long label carries and without leading punctuation (so the
/// line can never read as a command-line option). "A task" when empty.
pub fn spoken_label(label: &str) -> String {
    let all: Vec<&str> = label
        .split_whitespace()
        .map(|w| w.trim_end_matches('…'))
        .filter(|w| !w.is_empty())
        .collect();
    let mut words: Vec<&str> = all.iter().copied().take(LABEL_WORDS).collect();
    // A label that was cut must not end on a word that leads somewhere
    // ("…in calc.py is needs you").
    if words.len() < all.len() {
        while words.len() > 1 && is_dangling(words[words.len() - 1]) {
            words.pop();
        }
    }
    let joined = words.join(" ");
    let trimmed = joined
        .trim_start_matches(|c: char| !c.is_alphanumeric())
        .trim_end_matches(|c: char| !c.is_alphanumeric() && c != ')' && c != '"');
    if trimmed.is_empty() {
        "A task".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Words a cut label should not end on.
fn is_dangling(word: &str) -> bool {
    const DANGLING: &[&str] = &[
        "a", "an", "the", "and", "or", "but", "to", "of", "in", "on", "at", "for", "with", "from",
        "by", "into", "is", "are", "was", "be", "my", "our", "your", "its", "that", "this",
    ];
    let w = word.to_lowercase();
    DANGLING.contains(&w.trim_matches(|c: char| !c.is_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use JobState::*;

    #[test]
    fn a_task_is_named_by_its_project() {
        assert_eq!(
            spoken_name(Some("demo-repo"), "The add function in calc dot py…"),
            "Task in demo-repo"
        );
        assert_eq!(spoken_name(None, "Fix the pill"), "Fix the pill");
        assert_eq!(spoken_name(Some("  "), "Fix the pill"), "Fix the pill");
    }

    #[test]
    fn a_settled_run_is_announced_without_reading_the_question() {
        assert_eq!(
            alert_line(Running, Done, None, "Task in demo-repo").as_deref(),
            Some("Task in demo-repo: done.")
        );
        assert_eq!(
            alert_line(Running, Failed, None, "Fix the add function").as_deref(),
            Some("Fix the add function failed.")
        );
        assert_eq!(
            alert_line(Running, NeedsYou, None, "Task in demo-repo").as_deref(),
            Some("Task in demo-repo needs you.")
        );
    }

    #[test]
    fn a_finished_task_says_when_its_review_broke_off() {
        let line = |after, review| alert_line(Running, after, Some(review), "Task in demo-repo");
        assert_eq!(
            line(Done, Verification::Unfinished).as_deref(),
            Some("Task in demo-repo: done. The extra review did not finish.")
        );
        for review in [
            Verification::ReportedPass,
            Verification::Unverified,
            Verification::Skipped,
        ] {
            assert_eq!(
                line(Done, review).as_deref(),
                Some("Task in demo-repo: done."),
                "{review:?}"
            );
        }
    }

    #[test]
    fn a_finished_task_says_when_a_local_check_still_failed() {
        let review = Some(Verification::ChecksFailed);
        assert_eq!(
            alert_line(Running, Done, review, "Task in demo-repo").as_deref(),
            Some("Task in demo-repo: done. A local check still failed.")
        );
    }

    #[test]
    fn cancelled_and_unchanged_jobs_are_quiet() {
        assert_eq!(alert_line(Running, Cancelled, None, "Fix it"), None);
        assert_eq!(alert_line(Running, Running, None, "Fix it"), None);
        assert_eq!(alert_line(Running, Queued, None, "Fix it"), None);
        for before in [Queued, NeedsYou, Done, Failed, Cancelled] {
            for after in [Done, NeedsYou, Failed] {
                assert_eq!(alert_line(before, after, None, "Fix it"), None);
            }
        }
    }

    #[test]
    fn the_label_is_cut_to_six_words_without_its_ellipsis() {
        assert_eq!(
            spoken_label("Add a subtract function to the calculator…"),
            "Add a subtract function"
        );
        assert_eq!(spoken_label("Fix calc…"), "Fix calc");
        assert_eq!(
            spoken_label("The add function in calc.py is wrong.…"),
            "The add function in calc.py"
        );
        // A label that fits keeps its own last word.
        assert_eq!(spoken_label("Look it up for"), "Look it up for");
        assert_eq!(spoken_label("  "), "A task");
        assert_eq!(spoken_label("--rm everything"), "rm everything");
    }
}
