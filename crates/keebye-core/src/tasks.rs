//! Project hints, job state and shared data for coding task review.
//! The desktop client composes a draft in `src-tauri/src/factory_tasks.rs`.
//! The local runner validates the chosen checkout and permissions at start.
//!
//! Three decisions live here, all pure.
//!
//! **Which project was meant** ([`project_hint`]). Keebye suggests a project
//! for review. In order of preference it uses a project named in the speech,
//! the folder the focused terminal is in, the last project a task was started
//! in. The user can change it before starting, and every rule below
//! prefers no hint over a wrong one:
//!
//! - Speech is compared on a normalised key (lower case, letters and digits
//!   only), over windows of one to three spoken words joined together. That
//!   absorbs case, separators and the speech model splitting or joining a
//!   name ("geek bye" for `geek-bye`).
//! - A near miss counts only for keys of six characters or more that start
//!   with the same letter, within one edit (two from twelve characters). So
//!   "keeby" finds `keebye`, and "key buy" (three edits away) does not. A
//!   project's id is matched too, but only exactly. A short prefix on a
//!   common noun also requires an exact match ("my note" vs `my-notes`).
//! - A project whose name is an everyday word ("test", "notes", "docs") is
//!   only taken as named when the speech points at it: "in notes", "the docs
//!   project". Otherwise "add a test for the pill" would pick a project called
//!   Test. [`EVERYDAY`] is a short list of names that clash in practice, not a
//!   dictionary; a clash it misses costs a wrong hint the user sees on the
//!   card before anything starts.
//! - The longest match wins ("keebye web" is `keebye-web`, not `keebye`), and
//!   it must be one project. Two projects matching equally well give no hint
//!   from the speech.
//! - The folder is matched from the path alone, deepest component first, so a
//!   terminal in `~/code/keebye/src-tauri` finds `keebye` without touching the
//!   disk. Everyday names are tried last: `~/keebye/docs` is `keebye` even
//!   when a `docs` project exists.
//! - The last project is offered only while it is still available.
//!
//! **Legacy cap comparison** ([`needs_second_confirmation`]) is preserved for
//! callers of the earlier contract. The desktop runner enforces its own checks.
//!
//! **Whether to keep asking for status** ([`should_poll`]): only while a job
//! is queued, running or waiting for the user.
//!
//! The types are the contract's JSON. A job state this build does not know is
//! refused at parse time rather than guessed at: showing a job as finished
//! when it is not, or polling forever for one that is, are both worse than
//! saying the answer could not be read.

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

/// A project available for review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
}

/// A draft for review. Nothing has started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub draft_id: String,
    /// `None` when the user still needs to choose a project.
    pub project: Option<Project>,
    /// The chosen coding agent. Older drafts can omit it or send `null`.
    #[serde(default)]
    pub specialist: Option<String>,
    /// English text produced by the translation model, awaiting human review.
    #[serde(default)]
    pub translated: bool,
    pub task: String,
    #[serde(default)]
    pub label: String,
    /// Suggested review level. The desktop runner treats `edit_pr` as an
    /// edit requiring extra review. It never grants publication rights.
    pub autonomy: String,
    /// A clarifying question, or `None`.
    pub question: Option<String>,
}

/// Where a started task stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    NeedsYou,
    Done,
    Failed,
    Cancelled,
}

impl JobState {
    /// Whether the job can still change without the user starting something.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::NeedsYou)
    }
}

/// The optional check and repair stage requested at start. Even a passing
/// result is the agent's report, never a certification by Keebye.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verification {
    Pending,
    Running,
    ReportedPass,
    ChecksFailed,
    Unverified,
    /// The task finished, but its review broke off. A repair that breaks off
    /// leaves `ChecksFailed`: the failing check that started it still stands.
    Unfinished,
    Skipped,
}

/// The account's usage limit holding a task up. Both times are ISO 8601, UTC.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimit {
    /// `None` when the agent named no time.
    pub resets_at: Option<String>,
    /// When Keebye continues the task by itself, or `None` when it does not.
    pub retry_at: Option<String>,
    /// The other agent when it is installed, to continue the task with.
    pub other_agent: Option<String>,
}

/// A task started through the tasks scope.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub task: String,
    pub state: JobState,
    /// The access the task and every reply to it run with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<String>,
    /// Who does it: `"claude"` or `"codex"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Omitted for ordinary single-turn tasks and replies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<Verification>,
    /// The task waits for the reset ([`JobState::Running`]) or stopped at the
    /// limit ([`JobState::Failed`]). The person can continue it either way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<UsageLimit>,
    /// Which time the prompt is sent, of `rounds`. Only when it is sent more
    /// than once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds: Option<u32>,
    /// Set only in [`JobState::NeedsYou`].
    #[serde(default)]
    pub question: Option<String>,
    /// Set only in [`JobState::Done`] or [`JobState::Failed`].
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Whether status is worth asking for again: some job is queued, running or
/// waiting for the user.
pub fn should_poll(jobs: &[Job]) -> bool {
    jobs.iter().any(|job| job.state.is_active())
}

/// Rank of an autonomy level. An unknown value ranks with the highest, so a
/// level this build has never heard of is never treated as harmless.
fn autonomy_rank(level: &str) -> u8 {
    match level {
        "read" => 0,
        "edit" => 1,
        _ => 2,
    }
}

/// Compare legacy levels under a user's `cap` (`read < edit < edit_pr`).
/// The desktop runner independently checks both draft and edited prompt,
/// and requires confirmation for an `edit_pr` request even at the highest cap.
pub fn needs_second_confirmation(task_autonomy: &str, cap: &str) -> bool {
    autonomy_rank(task_autonomy) > autonomy_rank(cap)
}

/// Project names that are also everyday words in a spoken task. Such a
/// project is named only when the speech points at it (see [`pointed_at`]).
const EVERYDAY: &[&str] = &[
    "admin",
    "api",
    "app",
    "apps",
    "backend",
    "blog",
    "bug",
    "build",
    "client",
    "code",
    "config",
    "core",
    "dashboard",
    "data",
    "demo",
    "design",
    "doc",
    "docs",
    "documentation",
    "experiments",
    "factory",
    "fix",
    "frontend",
    "home",
    "idea",
    "ideas",
    "infra",
    "internal",
    "landing",
    "main",
    "marketing",
    "misc",
    "mobile",
    "note",
    "notes",
    "ops",
    "personal",
    "playground",
    "project",
    "projects",
    "release",
    "research",
    "sales",
    "sandbox",
    "script",
    "scripts",
    "server",
    "site",
    "support",
    "task",
    "tasks",
    "test",
    "testing",
    "tests",
    "tool",
    "tools",
    "web",
    "website",
    "work",
];

/// Words that point at a project when they come right before its name
/// (optionally with one of [`ARTICLES`] between).
const POINTERS_BEFORE: &[&str] = &["in", "into", "inside", "within", "on", "for"];
const ARTICLES: &[&str] = &["the", "my", "our"];
/// Words that point at a project when they come right after its name.
const POINTERS_AFTER: &[&str] = &["project", "repo", "repository"];

/// Lower case, letters and digits only.
fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn is_everyday(key: &str) -> bool {
    EVERYDAY.contains(&key)
}

/// The keys a project answers to: its name first, then its id.
fn project_keys(project: &Project) -> Vec<String> {
    vec![key(&project.name), key(&project.id)]
}

/// Whether the words around `words[start..end]` point at it as a project.
fn pointed_at(words: &[String], start: usize, end: usize) -> bool {
    let after = words
        .get(end)
        .is_some_and(|w| POINTERS_AFTER.contains(&w.as_str()));
    let mut before = start;
    if before > 0 && ARTICLES.contains(&words[before - 1].as_str()) {
        before -= 1;
    }
    after || (before > 0 && POINTERS_BEFORE.contains(&words[before - 1].as_str()))
}

/// Edits allowed between a spoken window and a project key of `len`
/// characters. Short names get none: one edit turns too many short words into
/// each other.
fn allowed_edits(len: usize) -> usize {
    match len {
        0..=5 => 0,
        6..=11 => 1,
        _ => 2,
    }
}

/// Levenshtein distance, or `None` once it is known to exceed `max`.
fn edits_within(a: &[char], b: &[char], max: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let substitute = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(diagonal + 1);
        }
        if row.iter().min().is_some_and(|best| *best > max) {
            return None;
        }
    }
    Some(row[b.len()]).filter(|d| *d <= max)
}

/// How well a spoken window matches a project key: exact beats near, then the
/// longer key wins. `None` for no match. Only a name is matched loosely
/// (`loose`): an id is often a prefixed or generated string, where one edit
/// away means nothing.
fn window_score(
    window: &str,
    pointed: bool,
    project_key: &str,
    loose: bool,
) -> Option<(u8, usize)> {
    let len = project_key.chars().count();
    if len == 0 {
        return None;
    }
    if window == project_key {
        return (pointed || !is_everyday(project_key)).then_some((1, len));
    }
    let max = allowed_edits(len);
    if !loose || max == 0 || is_everyday(project_key) || is_everyday(window) {
        return None;
    }
    if window.chars().next() != project_key.chars().next()
        || window.chars().count().abs_diff(len) > max
    {
        return None;
    }
    let (w, k): (Vec<char>, Vec<char>) = (window.chars().collect(), project_key.chars().collect());
    edits_within(&w, &k, max)?;
    // With only one or two distinctive letters, a small recognition
    // error can make an ordinary phrase look like a project. Check the
    // normalized key so spaces, hyphens and joined spellings agree.
    let short_prefix = project_key
        .char_indices()
        .skip(1)
        .take(2)
        .any(|(start, _)| is_everyday(&project_key[start..]));
    (!short_prefix).then_some((0, len))
}

/// The one project the speech names, if it names exactly one.
fn spoken_project(spoken: &str, projects: &[Project]) -> Option<String> {
    let words: Vec<String> = spoken
        .split(|c: char| !c.is_alphanumeric())
        .map(key)
        .filter(|w| !w.is_empty())
        .collect();
    let keys: Vec<Vec<String>> = projects.iter().map(project_keys).collect();

    let mut best: Option<(u8, usize)> = None;
    let mut winners: Vec<&str> = Vec::new();
    for size in 1..=3 {
        for start in 0..words.len().saturating_sub(size - 1) {
            let window = words[start..start + size].concat();
            let pointed = pointed_at(&words, start, start + size);
            for (project, keys) in projects.iter().zip(&keys) {
                let Some(score) = keys
                    .iter()
                    .enumerate()
                    .filter_map(|(i, k)| window_score(&window, pointed, k, i == 0))
                    .max()
                else {
                    continue;
                };
                if best.is_none_or(|b| score > b) {
                    best = Some(score);
                    winners.clear();
                }
                if best == Some(score) && !winners.contains(&project.id.as_str()) {
                    winners.push(&project.id);
                }
            }
        }
    }
    match winners.as_slice() {
        [only] => Some((*only).to_string()),
        _ => None,
    }
}

/// The project a folder belongs to, from the path alone: the deepest
/// component that is one project's name. Everyday names are tried last.
fn folder_project(cwd: &Path, projects: &[Project]) -> Option<String> {
    let keys: Vec<Vec<String>> = projects.iter().map(project_keys).collect();
    let mut everyday_match = None;
    for component in cwd.components().rev() {
        let Component::Normal(name) = component else {
            continue;
        };
        let folder = key(&name.to_string_lossy());
        if folder.is_empty() {
            continue;
        }
        let mut owners = projects
            .iter()
            .zip(&keys)
            .filter(|(_, keys)| keys.contains(&folder))
            .map(|(project, _)| project.id.as_str());
        let (Some(owner), None) = (owners.next(), owners.next()) else {
            continue;
        };
        if !is_everyday(&folder) {
            return Some(owner.to_string());
        }
        everyday_match.get_or_insert_with(|| owner.to_string());
    }
    everyday_match
}

/// Keebye's guess at the project a spoken task is for, as a project id: a
/// project named in `spoken`, else the project `cwd` (the focused terminal's
/// folder) sits in, else `last` (the project of the last task started) while
/// it is still listed. `None` when nothing points at one project.
pub fn project_hint(
    spoken: &str,
    projects: &[Project],
    cwd: Option<&Path>,
    last: Option<&str>,
) -> Option<String> {
    spoken_project(spoken, projects)
        .or_else(|| cwd.and_then(|cwd| folder_project(cwd, projects)))
        .or_else(|| {
            last.filter(|last| projects.iter().any(|p| p.id == *last))
                .map(str::to_string)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(id: &str, name: &str) -> Project {
        Project {
            id: id.to_string(),
            name: name.to_string(),
        }
    }

    fn projects() -> Vec<Project> {
        vec![
            project("p-keebye", "keebye"),
            project("p-geekbye", "geek-bye"),
            project("p-backend", "Geek Bye Backend"),
            project("p-factory", "aiescu-factory"),
        ]
    }

    fn hint(spoken: &str) -> Option<String> {
        project_hint(spoken, &projects(), None, None)
    }

    fn job(state: JobState) -> Job {
        Job {
            id: "j".into(),
            label: String::new(),
            project: None,
            task: String::new(),
            state,
            autonomy: None,
            agent: None,
            verification: None,
            limit: None,
            round: None,
            rounds: None,
            question: None,
            summary: None,
            updated_at: None,
        }
    }

    #[test]
    fn a_project_named_in_the_speech_is_the_hint() {
        assert_eq!(
            hint("fix the stuck pill in keebye").as_deref(),
            Some("p-keebye")
        );
        assert_eq!(
            hint("Keebye, the pill is stuck").as_deref(),
            Some("p-keebye")
        );
        assert_eq!(
            hint("check keebye's release notes").as_deref(),
            Some("p-keebye")
        );
    }

    #[test]
    fn case_separators_and_split_or_joined_words_do_not_matter() {
        assert_eq!(
            hint("update Geek Bye pricing").as_deref(),
            Some("p-geekbye")
        );
        assert_eq!(hint("update geekbye pricing").as_deref(), Some("p-geekbye"));
        assert_eq!(
            hint("update GEEK-BYE pricing").as_deref(),
            Some("p-geekbye")
        );
        assert_eq!(
            hint("restart the aiescu factory worker").as_deref(),
            Some("p-factory")
        );
    }

    #[test]
    fn the_longest_name_wins_over_a_shorter_one_inside_it() {
        assert_eq!(
            hint("add a route to geek bye backend").as_deref(),
            Some("p-backend")
        );
        assert_eq!(
            hint("add a route to geekbye backend").as_deref(),
            Some("p-backend")
        );
        let similar = vec![project("a", "keebye"), project("b", "keebye-web")];
        assert_eq!(
            project_hint("the keebye web header is off", &similar, None, None).as_deref(),
            Some("b")
        );
        assert_eq!(
            project_hint("the keebye header is off", &similar, None, None).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn a_near_miss_matches_only_long_names_within_one_edit() {
        assert_eq!(hint("fix the pill in keeby").as_deref(), Some("p-keebye"));
        assert_eq!(hint("fix the pill in keebie").as_deref(), Some("p-keebye"));
        // Three edits away, and split in two: not the project.
        assert_eq!(hint("the key buy button is broken"), None);
        assert_eq!(hint("keep by the old layout"), None);
        // Same distance but a different first letter.
        assert_eq!(hint("fix the pill in beebye"), None);
        // One edit from the id `p-keebye`, which is never matched loosely.
        assert_eq!(hint("fix the pill in peebye"), None);
        // Short names never match loosely.
        let short = vec![project("a", "atlas"), project("b", "pilot")];
        assert_eq!(
            project_hint("check the atlas", &short, None, None).as_deref(),
            Some("a")
        );
        assert_eq!(project_hint("check the atlus", &short, None, None), None);
        assert_eq!(project_hint("the pill is stuck", &short, None, None), None);
    }

    #[test]
    fn a_long_name_tolerates_two_edits() {
        let list = vec![project("a", "observatory-api")];
        assert_eq!(
            project_hint("deploy observatori ap", &list, None, None).as_deref(),
            Some("a")
        );
        assert_eq!(
            project_hint("deploy the observer app", &list, None, None),
            None
        );
    }

    #[test]
    fn short_prefixes_on_common_nouns_need_an_exact_project_name() {
        let list = vec![project("p1", "AI-Factory"), project("p2", "my-notes")];
        let hint = |spoken: &str| project_hint(spoken, &list, None, None);
        for spoken in [
            "Create a factory method.",
            "Write tests for a factory.",
            "The AI factor in hiring matters.",
            "Look up the Air Factory brand.",
            "Update my note about the parser.",
        ] {
            assert_eq!(hint(spoken), None, "{spoken}");
        }
        assert_eq!(hint("Open the AI Factory repo.").as_deref(), Some("p1"));
        assert_eq!(hint("Review my-notes.").as_deref(), Some("p2"));
        assert_eq!(
            project_hint(
                "Create a factory method.",
                &list,
                Some(Path::new("projects/my-notes/src")),
                None,
            )
            .as_deref(),
            Some("p2"),
        );
        // A familiar spoken nickname should win over the generic phrase.
        let mut list = list;
        list.extend(projects());
        for (spoken, expected) in [
            ("Add a factory in Keeby.", "p-keebye"),
            ("Check the AI factor in geek bie.", "p-geekbye"),
            ("Update the geek bye backend.", "p-backend"),
            ("Review aiescu factori.", "p-factory"),
        ] {
            assert_eq!(
                project_hint(spoken, &list, None, None).as_deref(),
                Some(expected),
                "{spoken}"
            );
        }
    }

    #[test]
    fn equally_good_matches_for_two_projects_give_no_hint() {
        let twins = vec![project("a", "Keebye"), project("b", "keebye")];
        assert_eq!(project_hint("fix keebye", &twins, None, None), None);
        let near = vec![project("a", "keebyes"), project("b", "keebyer")];
        assert_eq!(project_hint("fix keebye", &near, None, None), None);
        // An exact name still beats a near one.
        let exact = vec![project("a", "keebye"), project("b", "keebyes")];
        assert_eq!(
            project_hint("fix keebye", &exact, None, None).as_deref(),
            Some("a")
        );
    }

    #[test]
    fn an_everyday_word_is_a_project_only_when_pointed_at() {
        let list = vec![
            project("t", "test"),
            project("n", "Notes"),
            project("d", "docs"),
        ];
        let hint = |spoken: &str| project_hint(spoken, &list, None, None);
        assert_eq!(hint("add a test for the pill"), None);
        assert_eq!(hint("I want to test this again"), None);
        assert_eq!(hint("write notes about the meeting"), None);
        assert_eq!(hint("update the docs"), None);
        assert_eq!(hint("add a login page in test").as_deref(), Some("t"));
        assert_eq!(hint("tidy the index in my notes").as_deref(), Some("n"));
        assert_eq!(
            hint("the docs project needs a sidebar").as_deref(),
            Some("d")
        );
        assert_eq!(
            hint("fix the search for the docs repo").as_deref(),
            Some("d")
        );
        // Never loosely: "tests" is not the project "test".
        assert_eq!(hint("run the suite in tests"), None);
    }

    #[test]
    fn a_project_is_also_found_by_its_id() {
        let list = vec![project("acme-app-backend", "Backend")];
        assert_eq!(
            project_hint("add a route to acme app backend", &list, None, None).as_deref(),
            Some("acme-app-backend")
        );
        // The name is an everyday word and nothing points at it.
        assert_eq!(project_hint("the backend is slow", &list, None, None), None);
    }

    #[test]
    fn the_terminal_folder_is_used_when_the_speech_names_nothing() {
        let list = projects();
        let at = |cwd: &str| project_hint("fix the stuck pill", &list, Some(Path::new(cwd)), None);
        assert_eq!(at("/Users/me/keebye").as_deref(), Some("p-keebye"));
        assert_eq!(
            at("/Users/me/code/keebye/src-tauri/src").as_deref(),
            Some("p-keebye")
        );
        assert_eq!(at("/Users/me/code/Geek_Bye").as_deref(), Some("p-geekbye"));
        assert_eq!(at("/Users/me/keebye-worktrees/ve-tasks"), None);
        assert_eq!(at("/"), None);
        assert_eq!(at(""), None);
    }

    #[test]
    fn the_deepest_folder_wins_and_everyday_names_come_last() {
        let list = vec![
            project("k", "keebye"),
            project("g", "geek-bye"),
            project("d", "docs"),
        ];
        let at = |cwd: &str| project_hint("tidy this up", &list, Some(Path::new(cwd)), None);
        assert_eq!(at("/Users/me/geek-bye/vendor/keebye").as_deref(), Some("k"));
        assert_eq!(at("/Users/me/keebye/docs").as_deref(), Some("k"));
        assert_eq!(at("/Users/me/docs/drafts").as_deref(), Some("d"));
    }

    #[test]
    fn a_folder_two_projects_share_is_skipped() {
        let list = vec![
            project("a", "keebye"),
            project("b", "Keebye"),
            project("c", "code"),
        ];
        assert_eq!(
            project_hint("x", &list, Some(Path::new("/Users/me/code/keebye")), None).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn speech_beats_the_folder_and_the_folder_beats_the_last_project() {
        let list = projects();
        let cwd = Path::new("/Users/me/geek-bye");
        assert_eq!(
            project_hint(
                "fix the pill in keebye",
                &list,
                Some(cwd),
                Some("p-factory")
            )
            .as_deref(),
            Some("p-keebye")
        );
        assert_eq!(
            project_hint("fix the pill", &list, Some(cwd), Some("p-factory")).as_deref(),
            Some("p-geekbye")
        );
        assert_eq!(
            project_hint("fix the pill", &list, None, Some("p-factory")).as_deref(),
            Some("p-factory")
        );
    }

    #[test]
    fn the_last_project_is_offered_only_while_it_is_still_listed() {
        assert_eq!(
            project_hint("fix the pill", &projects(), None, Some("p-gone")),
            None
        );
        assert_eq!(project_hint("fix the pill", &projects(), None, None), None);
    }

    #[test]
    fn empty_inputs_give_no_hint() {
        assert_eq!(
            project_hint(
                "fix keebye",
                &[],
                Some(Path::new("/Users/me/keebye")),
                Some("p")
            ),
            None
        );
        assert_eq!(project_hint("", &projects(), None, None), None);
        assert_eq!(project_hint("  ?! … ", &projects(), None, None), None);
        // A project with nothing to match on never matches the empty window.
        let blank = vec![project("", ""), project("--", "  ")];
        assert_eq!(
            project_hint("fix it", &blank, Some(Path::new("/a/b")), None),
            None
        );
    }

    #[test]
    fn non_ascii_names_are_compared_by_letters() {
        let list = vec![project("c", "Café Münster")];
        assert_eq!(
            project_hint("update the menu for café münster", &list, None, None).as_deref(),
            Some("c")
        );
    }

    #[test]
    fn edit_distance_is_exact_within_the_bound() {
        let d = |a: &str, b: &str, max| {
            edits_within(
                &a.chars().collect::<Vec<_>>(),
                &b.chars().collect::<Vec<_>>(),
                max,
            )
        };
        assert_eq!(d("keebye", "keebye", 1), Some(0));
        assert_eq!(d("keeby", "keebye", 1), Some(1));
        assert_eq!(d("keybuy", "keebye", 2), None);
        assert_eq!(d("keybuy", "keebye", 3), Some(3));
        assert_eq!(d("", "abc", 3), Some(3));
        assert_eq!(d("abc", "", 2), None);
    }

    #[test]
    fn a_second_confirmation_is_needed_above_the_cap() {
        for (task, cap, expected) in [
            ("read", "read", false),
            ("edit", "read", true),
            ("edit_pr", "read", true),
            ("read", "edit", false),
            ("edit", "edit", false),
            ("edit_pr", "edit", true),
            ("read", "edit_pr", false),
            ("edit", "edit_pr", false),
            ("edit_pr", "edit_pr", false),
        ] {
            assert_eq!(
                needs_second_confirmation(task, cap),
                expected,
                "{task} under {cap}"
            );
        }
    }

    #[test]
    fn an_unknown_autonomy_ranks_with_the_highest() {
        assert!(needs_second_confirmation("deploy", "edit"));
        assert!(needs_second_confirmation("", "read"));
        assert!(needs_second_confirmation("EDIT", "edit"));
        assert!(!needs_second_confirmation("deploy", "edit_pr"));
        assert!(!needs_second_confirmation("edit_pr", "whatever"));
        assert!(!needs_second_confirmation("read", ""));
    }

    #[test]
    fn polling_continues_only_while_a_job_is_active() {
        assert!(!should_poll(&[]));
        assert!(!should_poll(&[
            job(JobState::Done),
            job(JobState::Failed),
            job(JobState::Cancelled)
        ]));
        for active in [JobState::Queued, JobState::Running, JobState::NeedsYou] {
            assert!(
                should_poll(&[job(JobState::Done), job(active)]),
                "{active:?}"
            );
        }
    }

    #[test]
    fn the_contract_job_parses_and_round_trips() {
        let json = r#"{"id": "j1", "label": "keebye · builder", "project": "keebye",
            "task": "Fix the pill staying on Listening after release",
            "state": "needs_you", "question": "Should it also cover custom hotkeys?",
            "summary": null, "updated_at": "2026-11-23T10:02:11Z"}"#;
        let job: Job = serde_json::from_str(json).expect("contract job");
        assert_eq!(job.state, JobState::NeedsYou);
        assert_eq!(job.project.as_deref(), Some("keebye"));
        assert_eq!(
            job.question.as_deref(),
            Some("Should it also cover custom hotkeys?")
        );
        assert_eq!(job.summary, None);
        let again: Job =
            serde_json::from_str(&serde_json::to_string(&job).expect("serialises")).expect("back");
        assert_eq!(again, job);
    }

    #[test]
    fn verification_is_opt_in_and_distinct_from_job_completion() {
        let mut job = job(JobState::Done);
        assert!(serde_json::to_value(&job)
            .unwrap()
            .get("verification")
            .is_none());
        for (status, wire) in [
            (Verification::Pending, "pending"),
            (Verification::Running, "running"),
            (Verification::ReportedPass, "reported_pass"),
            (Verification::ChecksFailed, "checks_failed"),
            (Verification::Unverified, "unverified"),
            (Verification::Unfinished, "unfinished"),
            (Verification::Skipped, "skipped"),
        ] {
            job.verification = Some(status);
            let value = serde_json::to_value(&job).unwrap();
            assert_eq!(value["verification"], wire);
            assert_eq!(serde_json::from_value::<Job>(value).unwrap(), job);
        }
    }

    #[test]
    fn every_contract_state_parses_and_an_unknown_one_is_refused() {
        for (name, state) in [
            ("queued", JobState::Queued),
            ("running", JobState::Running),
            ("needs_you", JobState::NeedsYou),
            ("done", JobState::Done),
            ("failed", JobState::Failed),
            ("cancelled", JobState::Cancelled),
        ] {
            let parsed: JobState = serde_json::from_str(&format!("\"{name}\"")).expect(name);
            assert_eq!(parsed, state);
            assert_eq!(
                serde_json::to_string(&state).expect("serialises"),
                format!("\"{name}\"")
            );
        }
        for bad in [
            "\"paused\"",
            "\"Running\"",
            "\"\"",
            "null",
            "3",
            "\"needs-you\"",
        ] {
            assert!(serde_json::from_str::<JobState>(bad).is_err(), "{bad}");
        }
        assert!(serde_json::from_str::<Job>(r#"{"id": "j", "state": "exploded"}"#).is_err());
        assert!(serde_json::from_str::<Job>(r#"{"id": "j"}"#).is_err());
        // Only the id and the state are required.
        let bare: Job = serde_json::from_str(r#"{"id": "j", "state": "queued"}"#).expect("bare");
        assert_eq!(bare, job(JobState::Queued));
    }

    #[test]
    fn the_contract_draft_parses_with_and_without_a_project() {
        let json = r#"{"draft_id": "d1", "project": {"id": "p1", "name": "keebye"},
            "specialist": "builder",
            "task": "Fix the pill staying on Listening after release",
            "label": "keebye · builder", "autonomy": "edit", "question": null}"#;
        let draft: Draft = serde_json::from_str(json).expect("contract draft");
        assert_eq!(draft.project, Some(project("p1", "keebye")));
        assert_eq!(draft.autonomy, "edit");
        assert_eq!(draft.question, None);

        let open: Draft = serde_json::from_str(
            r#"{"draft_id": "d2", "project": null, "specialist": "builder", "task": "t",
                "label": "builder", "autonomy": "edit_pr", "question": "Which project?"}"#,
        )
        .expect("no project");
        assert_eq!(open.project, None);
        assert_eq!(open.question.as_deref(), Some("Which project?"));
        assert!(serde_json::from_str::<Draft>(r#"{"task": "t", "autonomy": "edit"}"#).is_err());
    }

    #[test]
    fn a_legacy_draft_with_no_specialist_still_parses() {
        let json = r#"{"draft_id": "d3", "project": {"id": "p1", "name": "keebye"},
            "specialist": null, "task": "do the thing", "label": "keebye",
            "autonomy": "read", "question": null}"#;
        let draft: Draft = serde_json::from_str(json).expect("null specialist");
        assert_eq!(draft.specialist, None);
        assert_eq!(draft.task, "do the thing");
        // Left out altogether reads the same, and a name is kept.
        let bare: Draft =
            serde_json::from_str(r#"{"draft_id": "d4", "task": "t", "autonomy": "read"}"#)
                .expect("no specialist field");
        assert_eq!(bare.specialist, None);
        let named: Draft = serde_json::from_str(
            r#"{"draft_id": "d5", "specialist": "builder", "task": "t", "autonomy": "edit"}"#,
        )
        .expect("named");
        assert_eq!(named.specialist.as_deref(), Some("builder"));
        // The dashboard is handed `specialist: null`, not a missing field.
        let out = serde_json::to_value(&draft).expect("serialises");
        assert_eq!(out["specialist"], serde_json::Value::Null);
        assert_eq!(
            serde_json::to_value(&named).unwrap()["specialist"],
            "builder"
        );
    }
}
