//! Compatibility helper for callers that match spoken phrases to a list of jobs.
//! The desktop client uses [`crate::ask::route`] at key-down. Explicit drafts
//! always go to the selected destination, and the user reviews a new coding
//! task before it starts. A reply is tied to a specific question or job.
//!
//! Decided in this order by [`route`]:
//!
//! 1. "new task …" is always a new task; the two words (and a ",", ":" or
//!    "." after them) are dropped.
//! 2. `tell <name> …`, where `<name>` is one to three spoken words naming a
//!    job, goes to that job with the prefix
//!    and the name (and a "," or ":" after it) dropped. A name is compared
//!    by its letters and digits only, in lower case (as in
//!    `tasks::project_hint`), against the job's project, its whole label, or
//!    the label's first two or three words. Of several matching jobs the most
//!    recently updated is chosen. Nothing is routed when no text is left.
//! 3. Otherwise, when exactly one job waits for the user and the speech
//!    starts like an answer ("yes", "no", "go ahead", "okay", …), it answers
//!    that job.
//! 4. Anything else is a new task.
//!
//! "to …" and "for …" start new tasks. For example, "for geek-bye, add a
//! readme" starts a new task in that project.
//!
//! A matching job may still be running. Callers must check it can accept a reply.

use crate::tasks::JobState;

/// A job as routing sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRef {
    pub job_id: String,
    pub label: String,
    pub project: Option<String>,
    pub state: JobState,
    /// ISO-8601 UTC, as the job carries it; compared as text.
    pub updated_at: Option<String>,
}

/// Where the speech goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Answer or continue this job with `text`.
    Job { job_id: String, text: String },
    /// Compose a new task from `text`.
    New { text: String },
}

/// Words that address a job when they come first.
const ADDRESS: &[&str] = &["tell"];
/// First words that make speech an answer to the one waiting job.
const ANSWER_STARTS: &[&str] = &[
    "yes", "yeah", "yep", "yup", "no", "nope", "nah", "ok", "okay", "sure", "go", "proceed",
    "continue", "approve", "approved", "apply", "correct", "right", "option", "both", "neither",
    "dont", "sounds",
];
/// Most spoken words in a job's name.
const MAX_NAME_WORDS: usize = 3;
/// Shortest name key that may match, so "to a…" never names a job "A".
const MIN_NAME_KEY: usize = 3;

/// Lower case, letters and digits only.
fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The words of `text` with their byte spans.
fn words(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, text.len()));
    }
    out
}

/// `text` after word `index`, trimmed, with a separator at its start dropped.
fn rest_after(text: &str, spans: &[(usize, usize)], index: usize) -> String {
    let from = spans.get(index + 1).map_or(text.len(), |(s, _)| *s);
    text[from..]
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | '.'))
        .trim()
        .to_string()
}

/// The keys a job answers to.
fn job_keys(job: &JobRef) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(project) = &job.project {
        keys.push(key(project));
    }
    let label = job.label.trim_end_matches('…');
    keys.push(key(label));
    let label_words: Vec<&str> = label.split_whitespace().collect();
    for n in 2..=MAX_NAME_WORDS.min(label_words.len()) {
        keys.push(key(&label_words[..n].join(" ")));
    }
    keys.retain(|k| k.chars().count() >= MIN_NAME_KEY);
    keys
}

/// The most recently updated of `jobs` (the first on a tie).
fn latest<'a>(jobs: impl Iterator<Item = &'a JobRef>) -> Option<&'a JobRef> {
    jobs.fold(None, |best: Option<&JobRef>, job| match best {
        Some(b) if b.updated_at >= job.updated_at => Some(b),
        _ => Some(job),
    })
}

/// Decide where `text` goes. See the module docs.
pub fn route(text: &str, jobs: &[JobRef]) -> Route {
    let text = text.trim();
    let spans = words(text);
    let word_key = |i: usize| spans.get(i).map(|(s, e)| key(&text[*s..*e]));

    if word_key(0).as_deref() == Some("new") && word_key(1).as_deref() == Some("task") {
        let rest = rest_after(text, &spans, 1);
        return Route::New {
            text: if rest.is_empty() {
                text.to_string()
            } else {
                rest
            },
        };
    }

    if word_key(0).is_some_and(|w| ADDRESS.contains(&w.as_str())) {
        // The longest name wins: "tell geek bye" before "tell geek".
        for n in (1..=MAX_NAME_WORDS).rev() {
            if spans.len() < 1 + n {
                continue;
            }
            let name: String = (1..=n).filter_map(word_key).collect();
            if name.chars().count() < MIN_NAME_KEY {
                continue;
            }
            let matching = jobs.iter().filter(|job| job_keys(job).contains(&name));
            if let Some(job) = latest(matching) {
                let rest = rest_after(text, &spans, n);
                if !rest.is_empty() {
                    return Route::Job {
                        job_id: job.job_id.clone(),
                        text: rest,
                    };
                }
            }
        }
    }

    let answers = word_key(0).is_some_and(|w| ANSWER_STARTS.contains(&w.as_str()));
    let mut waiting = jobs.iter().filter(|j| j.state == JobState::NeedsYou);
    if let (true, Some(job), None) = (answers, waiting.next(), waiting.next()) {
        return Route::Job {
            job_id: job.job_id.clone(),
            text: text.to_string(),
        };
    }

    Route::New {
        text: text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, label: &str, project: &str, state: JobState, at: &str) -> JobRef {
        JobRef {
            job_id: id.to_string(),
            label: label.to_string(),
            project: Some(project.to_string()),
            state,
            updated_at: Some(at.to_string()),
        }
    }

    fn to_job(id: &str, text: &str) -> Route {
        Route::Job {
            job_id: id.to_string(),
            text: text.to_string(),
        }
    }

    fn new(text: &str) -> Route {
        Route::New {
            text: text.to_string(),
        }
    }

    fn jobs() -> Vec<JobRef> {
        vec![
            job(
                "j1",
                "Fix the add function in calc…",
                "demo-repo",
                JobState::Done,
                "2026-11-25T10:00:00Z",
            ),
            job(
                "j2",
                "Write release notes",
                "geek-bye",
                JobState::Running,
                "2026-11-25T10:05:00Z",
            ),
        ]
    }

    #[test]
    fn tell_a_project_by_name() {
        assert_eq!(
            route("Tell demo repo, also add a subtract function.", &jobs()),
            to_job("j1", "also add a subtract function.")
        );
        assert_eq!(
            route("tell geek bye: use the new version", &jobs()),
            to_job("j2", "use the new version")
        );
    }

    #[test]
    fn to_and_for_start_a_new_task_in_that_project() {
        assert_eq!(
            route("For geek-bye mention the fix", &jobs()),
            new("For geek-bye mention the fix")
        );
        assert_eq!(
            route("To write release notes: keep them short", &jobs()),
            new("To write release notes: keep them short")
        );
    }

    #[test]
    fn tell_a_label_or_its_first_words() {
        assert_eq!(
            route("tell write release notes: keep them short", &jobs()),
            to_job("j2", "keep them short")
        );
        assert_eq!(
            route("tell fix the add, run the tests too", &jobs()),
            to_job("j1", "run the tests too")
        );
    }

    #[test]
    fn the_most_recently_updated_match_wins() {
        let mut list = jobs();
        list.push(job(
            "j3",
            "Bump version",
            "demo-repo",
            JobState::NeedsYou,
            "2026-11-25T11:00:00Z",
        ));
        assert_eq!(
            route("tell demo repo yes go ahead", &list),
            to_job("j3", "yes go ahead")
        );
        list[2].updated_at = Some("2026-11-25T09:00:00Z".to_string());
        assert_eq!(
            route("tell demo repo yes go ahead", &list),
            to_job("j1", "yes go ahead")
        );
    }

    #[test]
    fn an_address_that_names_no_job_is_speech_like_any_other() {
        assert_eq!(
            route("to do this, refactor the parser", &jobs()),
            new("to do this, refactor the parser")
        );
        assert_eq!(
            route("for the record, add logging", &jobs()),
            new("for the record, add logging")
        );
        // A name with nothing after it is not a message.
        assert_eq!(route("tell demo repo", &jobs()), new("tell demo repo"));
    }

    #[test]
    fn one_waiting_job_takes_the_speech() {
        let mut list = jobs();
        list[0].state = JobState::NeedsYou;
        assert_eq!(
            route("Yes, update the tests too.", &list),
            to_job("j1", "Yes, update the tests too.")
        );
        assert_eq!(
            route("Don't touch the tests.", &list),
            to_job("j1", "Don't touch the tests.")
        );
    }

    #[test]
    fn speech_that_is_not_an_answer_is_a_new_task_even_with_one_waiting() {
        let mut list = jobs();
        list[0].state = JobState::NeedsYou;
        assert_eq!(
            route("Add a dark mode to the settings page", &list),
            new("Add a dark mode to the settings page")
        );
    }

    #[test]
    fn two_waiting_jobs_need_a_name() {
        let mut list = jobs();
        list[0].state = JobState::NeedsYou;
        list[1].state = JobState::NeedsYou;
        assert_eq!(route("yes", &list), new("yes"));
        assert_eq!(route("tell geek bye yes", &list), to_job("j2", "yes"));
    }

    #[test]
    fn new_task_always_composes() {
        let mut list = jobs();
        list[0].state = JobState::NeedsYou;
        assert_eq!(route("New task: add a README", &list), new("add a README"));
        assert_eq!(
            route("new task, tell demo repo to add a README", &list),
            new("tell demo repo to add a README")
        );
        assert_eq!(route("New task.", &list), new("New task."));
    }

    #[test]
    fn no_jobs_means_a_new_task() {
        assert_eq!(route("tell demo repo hi", &[]), new("tell demo repo hi"));
        assert_eq!(route("  fix it  ", &[]), new("fix it"));
    }

    #[test]
    fn short_names_never_match() {
        let list = vec![job(
            "j9",
            "Go",
            "ab",
            JobState::Done,
            "2026-11-25T10:00:00Z",
        )];
        assert_eq!(route("tell ab do it", &list), new("tell ab do it"));
        assert_eq!(route("tell go do it", &list), new("tell go do it"));
    }

    #[test]
    fn a_job_without_a_project_is_named_by_its_label() {
        let list = vec![JobRef {
            job_id: "j5".into(),
            label: "Clean up imports".into(),
            project: None,
            state: JobState::Done,
            updated_at: None,
        }];
        assert_eq!(
            route("tell clean up imports: also sort them", &list),
            to_job("j5", "also sort them")
        );
    }
}
