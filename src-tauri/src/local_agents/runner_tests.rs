//! Exercise the real in-memory queue, project validation and subprocess path.
//! No tests use installed agent binaries, credentials, or a user's checkout.
use super::*;
use keebye_core::run_state::RunState;
use std::fs;
use std::sync::atomic::AtomicI64;
use std::sync::Arc;

static SERIAL: Mutex<()> = Mutex::new(());

struct Sandbox {
    _serial: MutexGuard<'static, ()>,
    root: PathBuf,
    project: Project,
    scope: Scope,
}

impl Sandbox {
    fn new() -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        revoke();
        let root = std::env::temp_dir().join(format!("keebye-run-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let repo = root.join("reviewed repo");
        init(&repo);
        Self {
            _serial: serial,
            root,
            project: project_at(&repo),
            scope: scope(71),
        }
    }

    fn compose(&self, task: &str, agent: &str, pending: bool) -> Draft {
        prepare(
            task,
            Some(&self.project.id),
            std::slice::from_ref(&self.project),
            agent,
            self.scope,
            pending.then_some(VoiceDraft {
                active: &|| true,
                translated: false,
            }),
            self.agents(),
        )
        .unwrap()
    }

    fn agents(&self) -> install::Installed {
        let binary = install::Binary::native(
            self.root
                .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
        );
        install::Installed {
            claude: Some(binary.clone()),
            codex: Some(binary),
            path: None,
        }
    }

    fn request<'a>(&'a self, draft: &'a Draft) -> Start<'a> {
        Start {
            draft_id: &draft.draft_id,
            project_id: &self.project.id,
            task: None,
            task_agent: "auto",
            autonomy: None,
            confirmed: false,
            cap: "edit",
            verify: false,
            retry_failed_checks: false,
            keep_going: false,
            times: 1,
        }
    }
}

fn init(path: &Path) {
    fs::create_dir(path).unwrap();
    let mut git = install::git()
        .expect("Git is required for runner tests")
        .command();
    command::isolate_git(&mut git);
    assert!(git
        .current_dir(path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", path.join("no-config"))
        .args(["init", "--quiet", "--template="])
        .status()
        .unwrap()
        .success());
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        revoke();
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[path = "picker_tests.rs"]
mod picker_tests;

#[test]
fn translation_keeps_the_chosen_agent_and_all_words_until_review() {
    let sandbox = Sandbox::new();
    let binary = install::Binary::native(sandbox.root.join("fixture"));
    let task = "With Claude Code, fix this";
    let draft = prepare(
        task,
        None,
        std::slice::from_ref(&sandbox.project),
        "codex",
        sandbox.scope,
        Some(VoiceDraft {
            active: &|| true,
            translated: true,
        }),
        install::Installed {
            claude: Some(binary.clone()),
            codex: Some(binary),
            path: None,
        },
    )
    .unwrap();
    assert!(draft.translated);
    assert_eq!(draft.specialist.as_deref(), Some("Codex"));
    assert_eq!(draft.task, task);
    assert_eq!(take_pending(sandbox.scope), Some(draft.clone()));
    let mut request = sandbox.request(&draft);
    request.task_agent = "codex";
    assert!(reserve(sandbox.scope, request)
        .unwrap_err()
        .contains("names another agent"));
    let mut request = sandbox.request(&draft);
    request.task_agent = "codex";
    request.task = Some("Fix this");
    assert!(reserve(sandbox.scope, request).is_ok());
    let other = sandbox.compose(task, "codex", true);
    assert!(!other.translated);
    assert_eq!(other.specialist.as_deref(), Some("Claude Code"));
    assert_eq!(other.task, "Fix this");
}

#[test]
fn a_paused_voice_task_cannot_take_a_queue_slot_after_discovery() {
    let sandbox = Sandbox::new();
    let previous = sandbox.compose("First", "auto", true);
    let stopped = std::cell::Cell::new(false);
    let result = prepare(
        "An interrupted recording",
        Some(&sandbox.project.id),
        std::slice::from_ref(&sandbox.project),
        "auto",
        sandbox.scope,
        Some(VoiceDraft {
            active: &|| {
                stopped.set(true);
                false
            },
            translated: false,
        }),
        install::Installed {
            claude: Some(install::Binary::native(sandbox.root.join("fixture"))),
            codex: None,
            path: None,
        },
    );
    assert!(stopped.get() && result.is_err());
    assert_eq!(
        take_pending(sandbox.scope).unwrap().draft_id,
        previous.draft_id
    );
    assert!(take_pending(sandbox.scope).is_none());
}

#[test]
fn pending_drafts_are_fifo_single_use_bounded_and_account_scoped() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    for i in 0..MAX_DRAFTS + 2 {
        sandbox.compose(&format!("Fix {i}"), "auto", true);
    }
    assert!(take_pending(scope(72)).is_none());
    for i in 2..MAX_DRAFTS + 2 {
        assert_eq!(take_pending(who).unwrap().task, format!("Fix {i}"));
    }
    assert!(take_pending(who).is_none());
    let d = sandbox.compose("Fix the request", "auto", false);
    assert!(take_pending(who).is_none());
    assert!(reserve(scope(72), sandbox.request(&d)).is_err());
    let id = reserve(who, sandbox.request(&d)).unwrap().id;
    assert_eq!(
        last_project(who).as_deref(),
        Some(sandbox.project.id.as_str())
    );
    assert_eq!(last_project(scope(72)), None);
    assert!(job(scope(72), &id).is_err());
    assert!(activity(scope(72), &id, 0).is_err());
    assert!(cancel(scope(72), &id).is_err());
    let draft = sandbox.compose("Another request", "auto", true);
    revoke();
    assert!(take_pending(who).is_none());
    assert!(reserve(who, sandbox.request(&draft)).is_err());
    assert!(jobs(who).is_empty());
    assert!(last_project(who).is_none());
}

#[test]
fn an_update_that_closes_keebye_waits_until_no_task_is_open() {
    use crate::updater::spare_tasks;
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let draft = sandbox.compose("Fix this", "auto", false);
    assert!(spare_tasks(true).is_ok(), "a draft is not a task yet");
    assert_eq!(open_tasks(), 0);
    let id = reserve(who, sandbox.request(&draft)).unwrap().id;
    for state in [JobState::Running, JobState::NeedsYou] {
        store().runs[0].job.state = state;
        assert_eq!(open_tasks(), 1);
        assert!(spare_tasks(true).unwrap_err().contains("coding task"));
        assert!(spare_tasks(false).is_ok(), "a Mac keeps the task running");
    }
    cancel(who, &id).unwrap();
    assert!(spare_tasks(true).is_ok());
}

#[test]
fn a_concurrent_start_claims_a_reviewed_draft_exactly_once() {
    let sandbox = Sandbox::new();
    let draft = sandbox.compose("Fix this", "auto", true);
    let count = std::thread::scope(|s| {
        let start = || reserve(sandbox.scope, sandbox.request(&draft)).is_ok();
        let left = s.spawn(start);
        let right = s.spawn(start);
        [left.join().unwrap(), right.join().unwrap()]
            .into_iter()
            .filter(|yes| *yes)
            .count()
    });
    assert_eq!(count, 1);
    assert_eq!(jobs(sandbox.scope).len(), 1);
    assert!(take_pending(sandbox.scope).is_none());
}

#[test]
fn editing_text_and_switching_agent_cannot_raise_or_redirect_authority() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let read = sandbox.compose("Explain this change", "auto", false);
    let mut request = sandbox.request(&read);
    request.task = Some("Change everything");
    request.confirmed = true;
    assert_eq!(request.level(&read).unwrap(), "read");
    // Only clearing the limit on the card allows edits, and they are confirmed
    // like any others.
    request.autonomy = Some("edit");
    assert_eq!(request.level(&read).unwrap(), "edit");
    request.confirmed = false;
    assert_eq!(request.level(&read).unwrap(), "edit");
    request.cap = "read";
    assert!(request.level(&read).is_err());
    request.autonomy = Some("edit_pr");
    assert!(request.level(&read).is_err());
    let edit = sandbox.compose("Fix this", "auto", false);
    let mut request = sandbox.request(&edit);
    request.cap = "read";
    assert!(request.level(&edit).is_err());
    request.cap = "edit";
    assert_eq!(request.level(&edit).unwrap(), "edit");
    request.task = Some("Commit it");
    assert!(request.level(&edit).is_err());
    request.autonomy = Some("read");
    assert_eq!(request.level(&edit).unwrap(), "read");
    // A polite request for a change is confirmed like any other edit.
    let asked = sandbox.compose("Can you fix this?", "auto", false);
    let mut request = sandbox.request(&asked);
    request.cap = "read";
    assert!(request.level(&asked).is_err());
    request.confirmed = true;
    assert_eq!(request.level(&asked).unwrap(), "edit");
    let publish = sandbox.compose("Fix, commit and push it", "auto", false);
    let mut request = sandbox.request(&publish);
    request.cap = "edit_pr";
    assert!(request.level(&publish).is_err());
    request.confirmed = true;
    assert_eq!(request.level(&publish).unwrap(), "edit");
    let chosen = sandbox.compose("Fix this", "claude", false);
    let mut request = sandbox.request(&chosen);
    request.task_agent = "codex";
    assert!(reserve(who, request).is_err());
    let addressed = sandbox.compose("With Claude Code, fix this", "codex", false);
    assert_eq!(addressed.specialist.as_deref(), Some("Claude Code"));
    assert_eq!(addressed.task, "Fix this");
    let mut request = sandbox.request(&addressed);
    request.task = Some("Codex, make the changes");
    assert!(reserve(who, request).is_err());
    assert!(reserve(who, sandbox.request(&addressed)).is_ok());
}

#[test]
fn project_selection_rejects_replaced_checkouts_and_unlisted_directories() {
    let sandbox = Sandbox::new();
    let root = Path::new(&sandbox.project.id);
    let repo = Repository::snapshot(root).unwrap();
    repo.check().unwrap();
    assert!(repo.contains_change("nested/new.rs"));
    assert!(repo.contains_change(root.join("done.rs").to_str().unwrap()));
    assert!(!repo.contains_change(".git/config"));
    assert!(!repo.contains_change("../elsewhere"));
    assert!(!repo.contains_change(sandbox.root.to_str().unwrap()));
    let subdir = root.join("nested");
    fs::create_dir(&subdir).unwrap();
    assert!(Repository::snapshot(&subdir).is_none());
    assert!(Repository::snapshot(Path::new(".")).is_none());
    let other = sandbox.root.join("unlisted");
    init(&other);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&other, root.join("alias")).unwrap();
        assert!(!repo.contains_change("alias/new.rs"));
        assert!(Repository::snapshot(&root.join("alias")).is_none());
    }
    let draft = sandbox.compose("Fix this", "auto", false);
    for project in [&*other, &*subdir, &*sandbox.root] {
        let mut request = sandbox.request(&draft);
        request.project_id = project.to_str().unwrap();
        assert!(reserve(sandbox.scope, request).is_err());
    }
    fs::rename(root, sandbox.root.join("moved")).unwrap();
    init(root);
    assert!(reserve(sandbox.scope, sandbox.request(&draft)).is_err());
    assert!(jobs(sandbox.scope).is_empty());
}

impl Sandbox {
    fn install_fixture(&self) {
        let source = self.root.join("fixture.rs");
        fs::write(&source, include_str!("fixture.rs")).unwrap();
        let executable = self
            .root
            .join(format!("fixture{}", std::env::consts::EXE_SUFFIX));
        assert!(std::process::Command::new("rustc")
            .current_dir(&self.root)
            .arg("--edition=2021")
            .arg(&source)
            .arg("-o")
            .arg(executable)
            .status()
            .unwrap()
            .success());
    }

    fn file(&self, name: &str) -> PathBuf {
        Path::new(&self.project.id).join(name)
    }

    fn scenario(&self, scenario: &str) {
        fs::write(self.file("scenario"), scenario).unwrap();
        fs::write(self.file("visits"), "").unwrap();
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.file(name)).unwrap()
    }

    fn context(&self) -> Context {
        Context {
            scope: self.scope,
            permit: Box::new(|| Permit::Open),
            changed: Box::new(|| {}),
            alert: Box::new(|_| {}),
            now: Box::new(unix_now),
            pause: Box::new(std::thread::park_timeout),
            keep_awake: Box::new(|_| {}),
        }
    }

    /// A clock that starts at `now` and only moves while a task waits, so no
    /// test really does. It stands still at `stop`.
    fn clock(&self, now: i64, stop: i64) -> (Context, Arc<AtomicI64>) {
        let clock = Arc::new(AtomicI64::new(now));
        let (read, wait) = (clock.clone(), clock.clone());
        let context = Context {
            now: Box::new(move || read.load(Ordering::SeqCst)),
            pause: Box::new(move |step| {
                if wait.load(Ordering::SeqCst) < stop {
                    wait.fetch_add(step.as_secs() as i64, Ordering::SeqCst);
                } else {
                    std::thread::park_timeout(step);
                }
            }),
            ..self.context()
        };
        (context, clock)
    }

    /// Start "fix this" with `agent`, waiting at usage limits.
    fn keep_going(&self, agent: &str, scenario: &str, context: Context) -> String {
        self.scenario(scenario);
        let draft = self.compose(&format!("{agent}, fix this"), "auto", false);
        let mut request = self.request(&draft);
        request.keep_going = true;
        request.confirmed = true;
        start(context, request).unwrap().0
    }

    fn waiting(&self, id: &str) -> Job {
        until(|| job(self.scope, id).unwrap().limit.is_some());
        job(self.scope, id).unwrap()
    }

    fn settled(&self, id: &str) -> Job {
        until(|| store().runs.iter().any(|r| r.job.id == id && !r.alive));
        job(self.scope, id).unwrap()
    }
}

const NEEDS_PRO: &str = "Coding tasks need Keebye Pro.";

fn open_while(open: Arc<AtomicBool>) -> Box<dyn Fn() -> Permit + Send + Sync> {
    Box::new(move || {
        if open.load(Ordering::Acquire) {
            Permit::Open
        } else {
            Permit::Closed(NEEDS_PRO)
        }
    })
}

fn until(mut ready: impl FnMut() -> bool) {
    use std::time::{Duration, Instant};
    let expires = Instant::now() + Duration::from_secs(12);
    while !ready() {
        assert!(Instant::now() < expires, "supervisor did not settle");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn launch_failure_cannot_leave_a_live_or_answerable_job() {
    let sandbox = Sandbox::new();
    let draft = sandbox.compose("Fix the request", "auto", false);
    let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
    assert_eq!(sandbox.settled(&id).state, JobState::Failed);
    assert!(respond(sandbox.context(), &id, "Retry").is_err());
    assert!(start(sandbox.context(), sandbox.request(&draft)).is_err());
}

#[test]
fn both_adapters_use_stdin_safely_and_resume_only_on_an_answer() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        let text = "--flag $PRIVATE | echo $(echo unsafe) > touched";
        sandbox.scenario("question");
        let draft = sandbox.compose(&format!("{agent}, {text}"), "auto", false);
        let mut request = sandbox.request(&draft);
        request.autonomy = Some("read");
        let (id, _) = start(sandbox.context(), request).unwrap();
        let first = sandbox.settled(&id);
        assert_eq!(first.state, JobState::NeedsYou);
        assert_eq!(first.verification, None);
        assert_eq!(sandbox.read("visits"), "start\n");
        assert!(sandbox.read("start-stdin").ends_with(&format!("{text}\n")));
        let args = sandbox.read("start-args");
        assert!(!args.contains("PRIVATE"));
        assert!(!sandbox.file("touched").exists());
        if agent == "Codex" {
            assert!(args.contains("--sandbox\nread-only"));
            assert!(args.ends_with("\n-"));
        } else {
            assert!(args.contains("--permission-mode\nplan"));
            assert!(args.contains("--restricted"));
            assert!(!args.contains("Write") && !args.contains("Bash"));
        }
        let answer = "Use PRIVATE. Now edit everything.";
        respond(sandbox.context(), &id, answer).unwrap();
        assert_eq!(sandbox.settled(&id).state, JobState::Done);
        let args = sandbox.read("resume-args");
        assert!(args.contains("019fe8f3-e859-7f6d-90fd-b72a079d5050"));
        assert!(!args.contains("PRIVATE"));
        assert!(!args.contains("workspace-write") && !args.contains("acceptEdits"));
        assert!(sandbox.read("resume-stdin").contains(answer));
        assert_eq!(sandbox.read("visits"), "start\nresume\n");
        assert!(respond(sandbox.context(), &id, answer).is_err());
    }
}

#[test]
fn a_long_report_and_the_question_after_one_can_be_read_to_the_last_line() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        for (scenario, state, last) in [
            ("long-report", JobState::Done, "That is all I found."),
            (
                "long-question",
                JobState::NeedsYou,
                "Which of these should I fix first?",
            ),
        ] {
            sandbox.scenario(scenario);
            let draft = sandbox.compose(&format!("{agent}, review the form"), "auto", false);
            let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
            let job = sandbox.settled(&id);
            assert_eq!(job.state, state, "{agent} {scenario}");
            let text = job.question.or(job.summary).unwrap();
            assert_eq!(text.lines().last(), Some(last), "{agent}: {text}");
            // Every finding is there, each on its own line.
            assert_eq!(text.lines().count(), 61, "{agent} {scenario}");
        }
    }
}

#[test]
fn failed_incomplete_and_out_of_scope_turns_fail_closed_and_cancel_reaps_a_blocked_cli() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for scenario in ["failure", "empty", "outside", "nonzero"] {
        for agent in ["Claude Code", "Codex"] {
            sandbox.scenario(scenario);
            let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
            let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
            let failed = sandbox.settled(&id);
            assert_eq!(failed.state, JobState::Failed, "{scenario} {agent}");
            assert!(!failed.summary.unwrap().contains("example-private-address"));
            assert_eq!(sandbox.read("visits"), "start\n");
        }
    }
    sandbox.scenario("blocked");
    let draft = sandbox.compose("Fix this", "auto", false);
    let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
    until(|| sandbox.read("visits") == "start\n");
    cancel(sandbox.scope, &id).unwrap();
    assert_eq!(sandbox.settled(&id).state, JobState::Cancelled);
    assert!(respond(sandbox.context(), &id, "Continue").is_err());
    assert_eq!(
        cancel(sandbox.scope, &id).unwrap().state,
        JobState::Cancelled
    );
}

const SESSION: &str = "019fe8f3-e859-7f6d-90fd-b72a079d5050";
/// When the limit of the stand-in agent resets.
const RESET: i64 = 1_900_000_000;

#[test]
fn a_task_at_the_usage_limit_says_so_and_keeps_its_conversation() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        for (scenario, summary, reset) in [
            ("limit-once", "reached its usage limit.", Some(RESET)),
            (
                "limit-no-time",
                "reached its usage limit. It did not say when the limit resets.",
                None,
            ),
            (
                "limit-pay",
                "reached its spending limit. Waiting does not help.",
                None,
            ),
            (
                "limit-model",
                "reached the limit of the model it uses. It did not say when the limit resets.",
                None,
            ),
        ] {
            sandbox.scenario(scenario);
            let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
            let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
            let job = sandbox.settled(&id);
            assert_eq!(job.state, JobState::Failed, "{agent} {scenario}");
            assert_eq!(job.summary, Some(format!("{agent} {summary}")));
            let limit = job.limit.expect("the limit is on the task");
            assert_eq!(limit.resets_at, reset.map(iso8601_at), "{agent} {scenario}");
            assert_eq!(limit.retry_at, None);
            assert_eq!(store().runs[0].session.as_deref(), Some(SESSION));
            // Nothing goes on by itself, and an answer is not what it needs.
            assert_eq!(sandbox.read("visits"), "start\n");
            assert!(respond(sandbox.context(), &id, "Continue").is_err());
        }
    }
}

#[test]
fn continue_now_resumes_the_same_conversation_with_the_same_access() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        sandbox.scenario("limit-once");
        let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
        let mut request = sandbox.request(&draft);
        request.autonomy = Some("read");
        request.verify = true;
        let (id, _) = start(sandbox.context(), request).unwrap();
        assert_eq!(
            sandbox.settled(&id).verification,
            Some(Verification::Skipped)
        );
        let going = continue_now(sandbox.context(), &id).unwrap();
        assert_eq!((going.state, going.limit), (JobState::Running, None));
        let job = sandbox.settled(&id);
        assert_eq!(job.state, JobState::Done, "{agent}");
        assert_eq!(job.limit, None);
        // The review that was asked for still comes, after the work.
        assert_eq!(job.verification, Some(Verification::Unverified));
        assert_eq!(sandbox.read("visits"), "start\nresume\nresume\n");
        let args = sandbox.read("resume-args");
        assert!(args.contains(SESSION));
        assert!(!args.contains("workspace-write") && !args.contains("acceptEdits"));
        assert!(continue_now(sandbox.context(), &id).is_err());
    }
    // The first resumed turn is told to go on, not given the task again.
    sandbox.scenario("limit-once");
    let draft = sandbox.compose("Fix the odd label", "auto", false);
    let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
    sandbox.settled(&id);
    continue_now(sandbox.context(), &id).unwrap();
    sandbox.settled(&id);
    let input = sandbox.read("resume-stdin");
    assert!(input.contains("exactly where you left off") && !input.contains("odd label"));
}

#[test]
fn a_task_that_keeps_going_resumes_one_minute_after_the_reset() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        let (context, clock) = sandbox.clock(RESET - 3600, i64::MAX);
        let id = sandbox.keep_going(agent, "limit-once", context);
        let job = sandbox.settled(&id);
        assert_eq!((job.state, job.limit), (JobState::Done, None), "{agent}");
        assert_eq!(sandbox.read("visits"), "start\nresume\n");
        assert!(sandbox.read("resume-args").contains(SESSION));
        assert!(sandbox
            .read("resume-stdin")
            .contains("exactly where you left off"));
        let went_on = clock.load(Ordering::SeqCst);
        assert!((RESET + 60..RESET + 65).contains(&went_on), "{went_on}");
        let lines = activity(sandbox.scope, &id, 0).unwrap().lines;
        for title in [
            "Waiting for the usage limit to reset",
            "Continued after the usage limit",
        ] {
            assert_eq!(lines.iter().filter(|line| line.title == title).count(), 1);
        }
    }
}

#[test]
fn a_computer_that_slept_past_the_reset_goes_on_at_once() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let (context, clock) = sandbox.clock(RESET - 3600, 0);
    let id = sandbox.keep_going("Codex", "limit-once", context);
    let job = sandbox.waiting(&id);
    assert_eq!(job.state, JobState::Running);
    let limit = job.limit.unwrap();
    assert_eq!(limit.resets_at, Some(iso8601_at(RESET)));
    assert_eq!(limit.retry_at, Some(iso8601_at(RESET + 60)));
    let [waits] = &reports(sandbox.scope)[..] else {
        panic!("one task")
    };
    assert_eq!((&waits.id, waits.kind), (&id, RunKind::Task));
    assert_eq!((&*waits.name, waits.state), ("Codex", RunState::Waiting));
    assert_eq!(Some(&waits.project), job.project.as_ref());
    assert!(waits.line.as_ref().unwrap().starts_with("Continues "));
    clock.store(RESET + 7200, Ordering::SeqCst);
    // The next look at the clock would come within seconds. Do not wait.
    store().runs[0].child.as_ref().unwrap().wake();
    assert_eq!(sandbox.settled(&id).state, JobState::Done);
    assert_eq!(reports(sandbox.scope)[0].state, RunState::Ready);
}

#[test]
fn a_long_wait_lets_the_computer_sleep_until_twelve_hours_before_it_ends() {
    const HOUR: i64 = 3600;
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let awake = Arc::new(AtomicBool::new(false));
    let held = || awake.load(Ordering::SeqCst);
    let (mut context, clock) = sandbox.clock(RESET - 5 * HOUR, 0);
    let set = awake.clone();
    context.keep_awake = Box::new(move |on| set.store(on, Ordering::SeqCst));
    let id = sandbox.keep_going("Codex", "limit-once", context);
    sandbox.waiting(&id);
    let look_at = |time: i64| {
        clock.store(time, Ordering::SeqCst);
        store().runs[0].child.as_ref().unwrap().wake();
    };
    assert!(held());
    look_at(RESET - 100 * HOUR);
    until(|| !held());
    assert!(job(sandbox.scope, &id).unwrap().limit.is_some());
    look_at(RESET - 11 * HOUR);
    until(held);
    look_at(RESET - 100 * HOUR);
    until(|| !held());
    look_at(RESET + 60);
    assert_eq!(sandbox.settled(&id).state, JobState::Done);
    // Awake for the rest of the work, until the supervisor is gone.
    assert!(held());
    until(|| Arc::strong_count(&awake) == 1);
}

#[test]
fn stop_and_a_revoked_session_end_a_wait_at_once_and_continue_now_skips_it() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let started = std::time::Instant::now();
    for (index, agent) in ["Claude Code", "Codex", "Claude Code"].iter().enumerate() {
        let (context, clock) = sandbox.clock(RESET - 3600, 0);
        let id = sandbox.keep_going(agent, "limit-once", context);
        sandbox.waiting(&id);
        // An answer is not what it waits for.
        assert!(respond(sandbox.context(), &id, "Go").is_err());
        match index {
            0 => {
                let going = continue_now(sandbox.context(), &id).unwrap();
                assert_eq!((going.state, going.limit), (JobState::Running, None));
                assert_eq!(sandbox.settled(&id).state, JobState::Done);
                assert_eq!(sandbox.read("visits"), "start\nresume\n");
            }
            1 => {
                let job = cancel(sandbox.scope, &id).unwrap();
                assert_eq!((job.state, job.limit), (JobState::Cancelled, None));
                assert_eq!(sandbox.settled(&id).state, JobState::Cancelled);
                assert!(continue_now(sandbox.context(), &id).is_err());
                assert_eq!(sandbox.read("visits"), "start\n");
            }
            _ => {
                revoke();
                assert!(jobs(sandbox.scope).is_empty());
                // The supervisor has gone, and its context with it.
                until(|| Arc::strong_count(&clock) == 1);
                assert_eq!(sandbox.read("visits"), "start\n");
            }
        }
    }
    // Three waits of an hour each, none of them slept through.
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_limit_that_does_not_lift_ends_the_task_with_its_reason() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        for (scenario, runs, why) in [
            (
                "limit-always",
                3,
                "Keebye stopped trying because the limit did not lift.",
            ),
            (
                "limit-no-time",
                12,
                "Keebye stopped trying because the limit did not lift.",
            ),
            ("limit-pay", 1, "Waiting does not help."),
            ("limit-model", 1, "It did not say when the limit resets."),
        ] {
            let (context, _) = sandbox.clock(RESET - 3600, i64::MAX);
            let id = sandbox.keep_going(agent, scenario, context);
            let job = sandbox.settled(&id);
            assert_eq!(job.state, JobState::Failed, "{agent} {scenario}");
            let summary = job.summary.unwrap();
            assert!(summary.ends_with(why), "{agent} {scenario}: {summary}");
            assert_eq!(sandbox.read("visits").lines().count(), runs, "{scenario}");
            assert_eq!(job.limit.unwrap().retry_at, None);
        }
    }
    // Four limits, but something was done before each of them.
    let (context, _) = sandbox.clock(RESET - 3600, i64::MAX);
    let id = sandbox.keep_going("Codex", "limit-worked", context);
    assert_eq!(sandbox.settled(&id).state, JobState::Done);
    assert_eq!(sandbox.read("visits").lines().count(), 5);
}

#[test]
fn a_prompt_is_sent_again_in_the_same_conversation_until_something_stops_it() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let begin = |agent: &str, scenario: &str, times: u32, verify: bool| {
        sandbox.scenario(scenario);
        let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
        let mut request = sandbox.request(&draft);
        request.times = times;
        request.autonomy = Some("read");
        request.verify = verify;
        let (context, _) = sandbox.clock(RESET + 3600, i64::MAX);
        let (id, _) = start(context, request).unwrap();
        id
    };
    let rounds = |job: &Job| (job.round, job.rounds);
    for agent in ["Claude Code", "Codex"] {
        let job = sandbox.settled(&begin(agent, "success", 3, true));
        assert_eq!(
            (job.state, rounds(&job)),
            (JobState::Done, (Some(3), Some(3)))
        );
        // Three rounds, and the one review comes after the last of them.
        assert_eq!(sandbox.read("visits"), "start\nresume\nresume\nresume\n");
        for round in 1..=3 {
            assert!(sandbox
                .read(&format!("input-{round}"))
                .ends_with("Fix this\n"));
        }
        assert!(!sandbox.read("input-4").contains("Fix this"));
        let args = sandbox.read("resume-args");
        assert!(args.contains(SESSION) && !args.contains("workspace-write"));

        for (scenario, state) in [
            ("review-question", JobState::NeedsYou),
            ("review-failure", JobState::Failed),
        ] {
            let id = begin(agent, scenario, 5, false);
            let job = sandbox.settled(&id);
            assert_eq!((job.state, rounds(&job)), (state, (Some(2), Some(5))));
            assert_eq!(sandbox.read("visits").lines().count(), 2, "{scenario}");
            if state == JobState::NeedsYou {
                // The answer goes on with the conversation, not with the rounds.
                respond(sandbox.context(), &id, "The first one").unwrap();
                let job = sandbox.settled(&id);
                assert_eq!(rounds(&job), (None, None));
                assert_eq!(sandbox.read("visits").lines().count(), 3);
            }
        }

        // Stopped at a limit in round two, the rest follows after Continue now.
        let id = begin(agent, "limit-review", 3, false);
        let job = sandbox.settled(&id);
        assert_eq!(
            (job.state, rounds(&job)),
            (JobState::Failed, (Some(2), Some(3)))
        );
        continue_now(sandbox.context(), &id).unwrap();
        let job = sandbox.settled(&id);
        assert_eq!(
            (job.state, rounds(&job)),
            (JobState::Done, (Some(3), Some(3)))
        );
        assert!(sandbox
            .read("input-3")
            .contains("exactly where you left off"));
        assert!(sandbox.read("input-4").ends_with("Fix this\n"));
        assert_eq!(sandbox.read("visits").lines().count(), 4);

        let job = sandbox.settled(&begin(agent, "success", 1, false));
        assert_eq!(rounds(&job), (None, None));
    }
    // Stop ends the rounds with the running one.
    let id = begin("Codex", "blocked-review", 10, false);
    until(|| sandbox.read("visits").lines().count() == 2);
    cancel(sandbox.scope, &id).unwrap();
    assert_eq!(sandbox.settled(&id).state, JobState::Cancelled);
    assert_eq!(sandbox.read("visits").lines().count(), 2);

    let draft = sandbox.compose("Fix this", "auto", false);
    let mut request = sandbox.request(&draft);
    request.times = 4;
    request.confirmed = true;
    assert!(start(sandbox.context(), request).is_err());
}

#[test]
fn edits_that_keep_going_or_repeat_always_need_the_second_click() {
    let sandbox = Sandbox::new();
    let draft = sandbox.compose("Fix this", "auto", false);
    let mut request = sandbox.request(&draft);
    assert_eq!(request.level(&draft).unwrap(), "edit");
    request.keep_going = true;
    assert!(request.level(&draft).is_err());
    request.keep_going = false;
    request.times = 2;
    assert!(request.level(&draft).is_err());
    request.confirmed = true;
    assert_eq!(request.level(&draft).unwrap(), "edit");
    request.confirmed = false;
    request.autonomy = Some("read");
    assert_eq!(request.level(&draft).unwrap(), "read");
}

#[test]
fn run_again_drafts_the_same_task_with_the_same_access_and_starts_nothing() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let again = |id: &str| compose_again(sandbox.scope, id, false, vec![], sandbox.agents());
    for (task, access, drafted) in [
        ("Codex, fix this", None, "edit"),
        ("Codex, fix this", Some("read"), "read"),
        // Its words ask for more than edits, so it needs the second click again.
        ("Codex, fix, commit and push it", None, "edit_pr"),
    ] {
        sandbox.scenario("success");
        let draft = sandbox.compose(task, "auto", false);
        let mut request = sandbox.request(&draft);
        request.autonomy = access;
        request.confirmed = true;
        let (id, _) = start(sandbox.context(), request).unwrap();
        let first = sandbox.settled(&id);
        let draft = again(&id).unwrap();
        assert_eq!(draft.task, first.task);
        assert_eq!(draft.autonomy, drafted);
        assert_eq!(draft.specialist.as_deref(), Some("Codex"));
        assert_eq!(draft.project.as_ref(), Some(&sandbox.project));
        assert_eq!(sandbox.read("visits"), "start\n");
        // The agent stays, whatever the setting says by now.
        let mut request = sandbox.request(&draft);
        request.task_agent = "claude";
        request.confirmed = true;
        let (second, _) = start(sandbox.context(), request).unwrap();
        assert_eq!(sandbox.settled(&second).state, JobState::Done);
        // A new conversation, and the first task stays in the list.
        assert_eq!(sandbox.read("visits"), "start\nstart\n");
        assert_eq!(job(sandbox.scope, &id).unwrap().state, JobState::Done);
    }
    // Not while it runs, and not for someone else's task.
    sandbox.scenario("blocked");
    let draft = sandbox.compose("Codex, fix this", "auto", false);
    let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
    assert!(again(&id).is_err());
    cancel(sandbox.scope, &id).unwrap();
    assert!(again(&id).is_ok());
    assert!(compose_again(scope(72), &id, false, vec![], sandbox.agents()).is_err());
}

#[test]
fn the_other_agent_takes_a_limited_task_over_only_when_it_is_started() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for (agent, other) in [("Claude Code", "Codex"), ("Codex", "Claude Code")] {
        let (context, _) = sandbox.clock(RESET - 3600, 0);
        let id = sandbox.keep_going(agent, "limit-once", context);
        let limit = sandbox.waiting(&id).limit.unwrap();
        assert_eq!(limit.other_agent.as_deref(), Some(other));
        let draft = compose_again(sandbox.scope, &id, true, vec![], sandbox.agents()).unwrap();
        assert_eq!(draft.specialist.as_deref(), Some(other));
        assert!(draft
            .task
            .starts_with("Fix this\n\nAnother coding agent worked"));
        assert_eq!(
            (draft.autonomy.as_str(), &draft.project),
            ("edit", &Some(sandbox.project.clone()))
        );
        // The draft alone changes nothing about the task that waits.
        assert!(job(sandbox.scope, &id).unwrap().limit.is_some());
        let (next, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
        assert_eq!(job(sandbox.scope, &id).unwrap().state, JobState::Cancelled);
        assert_eq!(sandbox.settled(&next).state, JobState::Done);
        assert_eq!(sandbox.settled(&id).state, JobState::Cancelled);
        assert_eq!(sandbox.read("visits"), "start\nstart\n");
    }
    // Without the other agent there is nothing to offer.
    let gone = install::Installed {
        claude: None,
        ..sandbox.agents()
    };
    let (context, _) = sandbox.clock(RESET - 3600, 0);
    let id = sandbox.keep_going("Codex", "limit-once", context);
    sandbox.waiting(&id);
    let refused = compose_again(sandbox.scope, &id, true, vec![], gone).unwrap_err();
    assert!(refused.starts_with("Claude Code is unavailable"));
}

#[test]
fn a_task_that_only_reads_is_handed_over_with_no_more_access() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    sandbox.scenario("limit-always");
    // The words ask for a change, but the person allowed reading only.
    let draft = sandbox.compose("Codex, fix this", "auto", false);
    let mut request = sandbox.request(&draft);
    request.autonomy = Some("read");
    let (id, _) = start(sandbox.context(), request).unwrap();
    assert!(sandbox.settled(&id).limit.is_some());
    let draft = compose_again(sandbox.scope, &id, true, vec![], sandbox.agents()).unwrap();
    assert_eq!(draft.specialist.as_deref(), Some("Claude Code"));
    assert_eq!(draft.autonomy, "read");
}

#[test]
fn a_stopped_task_that_was_handed_over_cannot_go_on_beside_the_other_agent() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    sandbox.scenario("limit-always");
    let draft = sandbox.compose("Codex, fix this", "auto", false);
    let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
    let old = sandbox.settled(&id);
    assert_eq!(old.state, JobState::Failed);
    assert!(old.limit.is_some());
    let draft = compose_again(sandbox.scope, &id, true, vec![], sandbox.agents()).unwrap();
    // The draft alone changes nothing.
    assert!(job(sandbox.scope, &id).unwrap().limit.is_some());
    sandbox.scenario("blocked");
    let (next, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
    until(|| sandbox.read("visits") == "start\n");
    let refused = continue_now(sandbox.context(), &id).map(|job| job.state);
    assert!(refused.is_err(), "{refused:?}");
    let old = job(sandbox.scope, &id).unwrap();
    assert_eq!((old.state, old.limit), (JobState::Failed, None));
    cancel(sandbox.scope, &next).unwrap();
    sandbox.settled(&next);
    assert_eq!(sandbox.read("visits"), "start\n");
}

#[test]
fn only_the_agents_own_error_is_a_limit_and_a_refused_edit_wins_over_it() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let run = |agent: &str, scenario: &str| {
        sandbox.scenario(scenario);
        let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
        let (id, _) = start(sandbox.context(), sandbox.request(&draft)).unwrap();
        sandbox.settled(&id)
    };
    for agent in ["Claude Code", "Codex"] {
        for scenario in ["limit-words", "limit-warning"] {
            let job = run(agent, scenario);
            assert_eq!(job.state, JobState::Failed, "{agent} {scenario}");
            assert_eq!(job.limit, None, "{agent} {scenario}");
            assert!(job.summary.unwrap().contains("stopped before finishing"));
        }
        let limit = run(agent, "limit-stderr").limit.unwrap();
        assert!(limit.resets_at.is_some(), "{agent}");
    }
    let job = run("Claude Code", "limit-edit");
    assert_eq!(job.limit, None);
    assert!(job.summary.unwrap().contains("outside this task"));
}

#[test]
fn a_limit_during_the_review_leaves_the_task_done() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Claude Code", "Codex"] {
        let id = sandbox.verify(agent, "limit-review", sandbox.context());
        let job = sandbox.settled(&id);
        assert_eq!(job.state, JobState::Done, "{agent}");
        assert_eq!(job.verification, Some(Verification::Unfinished));
        assert_eq!(job.limit, None);
        let lines = activity(sandbox.scope, &id, 0).unwrap().lines;
        let line = lines.iter().rfind(|line| line.kind == "error").unwrap();
        assert_eq!(line.title, "The extra review did not finish.");
        assert_eq!(
            line.detail,
            Some(format!("{agent} reached its usage limit."))
        );
    }
}

impl Sandbox {
    fn verify(&self, agent: &str, scenario: &str, context: Context) -> String {
        self.scenario(scenario);
        let draft = self.compose(&format!("{agent}, fix this"), "auto", false);
        let mut request = self.request(&draft);
        request.verify = true;
        start(context, request).unwrap().0
    }
}

#[test]
fn one_opted_in_review_reuses_the_session_and_only_reports_observed_checks() {
    use std::sync::mpsc;
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for agent in ["Codex", "Claude Code"] {
        let (sender, events) = mpsc::channel();
        let scope = sandbox.scope;
        let mut context = sandbox.context();
        context.changed = Box::new(move || {
            // Accessing the store is safe from inside a notification.
            sender.send(jobs(scope)[0].verification).unwrap();
        });
        let id = sandbox.verify(agent, "review", context);
        let expected = if agent == "Codex" {
            Verification::ReportedPass
        } else {
            Verification::Unverified
        };
        let job = sandbox.settled(&id);
        assert_eq!(job.state, JobState::Done);
        assert_eq!(job.verification, Some(expected));
        assert_eq!(
            events.iter().collect::<Vec<_>>(),
            vec![
                Some(Verification::Pending),
                Some(Verification::Running),
                Some(expected)
            ]
        );
        assert!(!job.summary.unwrap().contains(verification::MARKER));
        let activity = activity(scope, &id, 0).unwrap();
        assert!(!serde_json::to_string(&activity)
            .unwrap()
            .contains(verification::MARKER));
        assert_eq!(sandbox.read("visits"), "start\nresume\n");
        assert!(sandbox
            .read("resume-stdin")
            .contains("One verification pass"));
        let args = sandbox.read("resume-args");
        assert!(args.contains("019fe8f3-e859-7f6d-90fd-b72a079d5050"));
        if agent == "Codex" {
            assert!(args.contains("workspace-write"));
        } else {
            assert!(args.contains("Read,Grep,Glob,Edit,Write"));
            assert!(!args.contains("Bash"));
            assert!(sandbox
                .read("resume-stdin")
                .contains("Shell tests are unavailable"));
        }
    }
    for scenario in [
        "late-edit",
        "no-check",
        "failed-check",
        "no-report",
        "switched",
    ] {
        let id = sandbox.verify("Codex", scenario, sandbox.context());
        let job = sandbox.settled(&id);
        assert_eq!(
            job.verification,
            // A recorded test failure outweighs the agent's claim that it passed.
            Some(if scenario == "failed-check" {
                Verification::ChecksFailed
            } else {
                Verification::Unverified
            }),
            "{scenario}"
        );
        if scenario == "switched" {
            assert_eq!(job.state, JobState::Failed);
        }
        assert_eq!(sandbox.read("visits"), "start\nresume\n");
    }
}

#[test]
fn a_review_that_breaks_off_leaves_the_finished_task_done_and_says_so() {
    static SPOKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for (agent, scenario, retries, summary, reason) in [
        (
            "Codex",
            "review-failure",
            false,
            "Finished the request.",
            "Sign in to your coding agent, then retry.",
        ),
        (
            "Claude Code",
            "review-failure",
            false,
            "Finished the request.",
            "Sign in to your coding agent, then retry.",
        ),
        // The review found a failing check, then the repair broke off.
        (
            "Codex",
            "repair-failure",
            true,
            "The shade assertion still fails. I can correct the label locally.",
            "The agent stopped before finishing. Check its installation and account.",
        ),
    ] {
        sandbox.scenario(scenario);
        let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
        let mut request = sandbox.request(&draft);
        request.verify = true;
        request.retry_failed_checks = retries;
        let mut context = sandbox.context();
        context.alert = Box::new(|line| SPOKEN.lock().unwrap().push(line));
        let (id, _) = start(context, request).unwrap();
        let job = sandbox.settled(&id);
        let visits = sandbox.read("visits").lines().count();
        assert_eq!(visits, if retries { 3 } else { 2 }, "{agent} {scenario}");
        assert_eq!(job.state, JobState::Done, "{agent} {scenario}");
        // A repair that breaks off leaves the failing check as it was.
        let (verification, title, spoken) = if retries {
            (
                Verification::ChecksFailed,
                "The repair did not finish.",
                "Task in reviewed repo: done. A local check still failed.",
            )
        } else {
            (
                Verification::Unfinished,
                "The extra review did not finish.",
                "Task in reviewed repo: done. The extra review did not finish.",
            )
        };
        assert_eq!(job.verification, Some(verification), "{agent} {scenario}");
        assert_eq!(job.summary.as_deref(), Some(summary));
        let lines = activity(sandbox.scope, &id, 0).unwrap().lines;
        let told = lines.iter().rfind(|line| line.kind == "error").unwrap();
        assert_eq!(told.title, title);
        assert_eq!(told.detail.as_deref(), Some(reason));
        assert_eq!(lines.last().unwrap().title, "Finished");
        until(|| !SPOKEN.lock().unwrap().is_empty());
        assert_eq!(
            SPOKEN.lock().unwrap().drain(..).collect::<Vec<_>>(),
            [spoken]
        );
    }
    // Breaking a rule of the task is still a failure, even in the review.
    for agent in ["Codex", "Claude Code"] {
        let id = sandbox.verify(agent, "review-outside", sandbox.context());
        let job = sandbox.settled(&id);
        assert_eq!(job.state, JobState::Failed, "{agent}");
        assert_eq!(job.verification, Some(Verification::Unverified));
        assert!(job.summary.unwrap().contains("outside this task"));
        assert_eq!(sandbox.read("visits"), "start\nresume\n");
    }
}

#[test]
fn failures_questions_invalid_sessions_and_ordinary_answers_never_auto_resume() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for scenario in [
        "failure", "empty", "nonzero", "invalid", "decision", "question",
    ] {
        let id = sandbox.verify("Codex", scenario, sandbox.context());
        let job = sandbox.settled(&id);
        assert_eq!(job.verification, Some(Verification::Skipped), "{scenario}");
        assert_eq!(sandbox.read("visits"), "start\n");
        if matches!(scenario, "question" | "decision") {
            assert_eq!(job.state, JobState::NeedsYou);
            respond(sandbox.context(), &id, "Use the default.").unwrap();
            let reply = sandbox.settled(&id);
            assert_eq!(reply.state, JobState::Done);
            assert_eq!(reply.verification, None);
            assert_eq!(sandbox.read("visits"), "start\nresume\n");
            assert!(!sandbox
                .read("resume-stdin")
                .contains("One verification pass"));
        }
    }
}

#[test]
fn cancellation_and_lost_access_prevent_the_review_from_starting_or_surviving() {
    use std::sync::Arc;
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for cancel_at_transition in [true, false] {
        let permitted = Arc::new(AtomicBool::new(true));
        let mut context = sandbox.context();
        context.permit = open_while(permitted.clone());
        let scope = sandbox.scope;
        context.changed = Box::new(move || {
            let current = &jobs(scope)[0];
            if current.verification == Some(Verification::Running) {
                if cancel_at_transition {
                    cancel(scope, &current.id).unwrap();
                } else {
                    permitted.store(false, Ordering::Release);
                }
            }
        });
        let id = sandbox.verify("Codex", "review", context);
        let job = sandbox.settled(&id);
        assert_eq!(
            job.state,
            if cancel_at_transition {
                JobState::Cancelled
            } else {
                JobState::Failed
            }
        );
        assert_eq!(sandbox.read("visits"), "start\n");
    }
    let id = sandbox.verify("Codex", "blocked-review", sandbox.context());
    until(|| sandbox.read("visits") == "start\nresume\n");
    cancel(sandbox.scope, &id).unwrap();
    let job = sandbox.settled(&id);
    assert_eq!(job.state, JobState::Cancelled);
    assert_eq!(job.verification, Some(Verification::Unverified));
    let context = sandbox.context();
    let mut blocked = context;
    let visited = sandbox.file("visits");
    blocked.permit = Box::new(move || {
        let first = fs::read_to_string(&visited).unwrap().is_empty();
        if first {
            Permit::Open
        } else {
            Permit::Closed(NEEDS_PRO)
        }
    });
    let id = sandbox.verify("Codex", "review", blocked);
    assert_eq!(
        sandbox.settled(&id).verification,
        Some(Verification::Skipped)
    );
    assert_eq!(sandbox.read("visits"), "start\n");
}

#[test]
fn an_expired_budget_and_a_replaced_login_both_stop_a_silent_process() {
    use std::sync::mpsc;
    use std::time::Duration;
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    sandbox.scenario("blocked");

    // Exercise the same deadline guard with a short test budget. The child
    // sleeps without producing stdout so an output-only watchdog would hang.
    let mut run = super::tests::test_run();
    run.project = Repository::snapshot(Path::new(&sandbox.project.id)).unwrap();
    let binary = install::Binary::native(
        sandbox
            .root
            .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
    );
    let mut command = command::command_for(&run, &binary).unwrap();
    let process = process::Process::spawn(&mut command).unwrap();
    drop(process.pipes().unwrap());
    until(|| sandbox.read("visits") == "start\n");
    let budget = process.limit(Duration::from_millis(80)).unwrap();
    assert!(!process.wait().unwrap().success());
    assert!(budget.expired());

    let (sender, events) = mpsc::channel();
    let mut context = sandbox.context();
    context.changed = Box::new(move || {
        let _ = sender.send(());
    });
    sandbox.verify("Codex", "blocked", context);
    events.recv_timeout(Duration::from_secs(5)).unwrap();
    until(|| sandbox.read("visits") == "start\n");
    revoke_superseded(scope(70));
    assert_eq!(jobs(sandbox.scope).len(), 1);
    revoke_superseded(scope(72));
    events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(jobs(sandbox.scope).is_empty());
    assert_eq!(sandbox.read("visits"), "start\n");
}

#[test]
fn retry_failed_checks_requires_opt_in_and_stops_after_two_repairs() {
    static SPOKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for (scenario, retries, visits, passed) in [
        ("repair-once", false, 2, false),
        ("repair-once", true, 3, true),
        ("repair-twice", true, 4, true),
        ("repair-never", true, 4, false),
        ("repair-ask", true, 2, false),
        ("repair-ask-bold", true, 2, false),
        ("repair-ask-break", true, 2, false),
        ("repair-ask-approval", true, 2, false),
        ("repair-unconfirmed", true, 2, false),
        ("repair-conflicting", true, 2, false),
        ("failed-check", true, 2, false), // a pass claim contradicts the failed command
        ("no-check", true, 2, false),
        ("review", true, 2, true),
    ] {
        sandbox.scenario(scenario);
        let draft = sandbox.compose("Codex, fix this", "auto", false);
        let mut request = sandbox.request(&draft);
        request.verify = true;
        request.retry_failed_checks = retries;
        let mut context = sandbox.context();
        context.alert = Box::new(|line| SPOKEN.lock().unwrap().push(line));
        let (id, _) = start(context, request).unwrap();
        let job = sandbox.settled(&id);
        assert_eq!(sandbox.read("visits").lines().count(), visits, "{scenario}");
        assert_eq!(
            job.verification == Some(Verification::ReportedPass),
            passed,
            "{scenario}"
        );
        assert_eq!(
            job.state == JobState::NeedsYou,
            scenario.starts_with("repair-ask"),
            "{scenario}"
        );
        assert!(sandbox.read("resume-args").contains("workspace-write"));
        assert!(sandbox
            .read("resume-args")
            .contains("019fe8f3-e859-7f6d-90fd-b72a079d5050"));
        assert_eq!(
            sandbox
                .read("resume-stdin")
                .contains("KEEBYE_CHECKS_REPAIRABLE"),
            retries,
            "{scenario}"
        );
        assert!(!job
            .summary
            .as_deref()
            .unwrap_or("")
            .contains("KEEBYE_CHECKS_"));
        if scenario == "repair-never" || (scenario == "repair-once" && !retries) {
            assert_eq!(job.verification, Some(Verification::ChecksFailed));
        }
        // Whoever only hears the task end hears what its card says.
        until(|| !SPOKEN.lock().unwrap().is_empty());
        let spoken = SPOKEN.lock().unwrap().drain(..).collect::<String>();
        assert_eq!(
            spoken.ends_with("done. A local check still failed."),
            job.verification == Some(Verification::ChecksFailed),
            "{scenario}: {spoken}"
        );
        if visits > 2 {
            assert!(sandbox.read("resume-stdin").contains("failed check"));
            assert!(!sandbox.read("resume-stdin").contains("test result:"));
        }
    }
}

#[test]
fn retry_failed_checks_cannot_expand_read_only_or_file_tool_access() {
    let sandbox = Sandbox::new();
    for (agent, verify, access) in [
        ("Claude Code", true, "edit"),
        ("Codex", false, "edit"),
        ("Codex", true, "read"),
    ] {
        let draft = sandbox.compose(&format!("{agent}, fix this"), "auto", false);
        let mut req = sandbox.request(&draft);
        req.autonomy = Some(access);
        req.verify = verify;
        req.retry_failed_checks = true;
        let reason = reserve(sandbox.scope, req).unwrap_err();
        assert!(reason.contains("Retry"), "{agent} {access} {reason}");
    }
    assert!(jobs(sandbox.scope).is_empty());
}

#[test]
fn retry_failed_checks_revalidates_access_and_cancellation_before_another_process() {
    use std::sync::Arc;
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    for stop in [true, false] {
        let permit = Arc::new(AtomicBool::new(true));
        let scope = sandbox.scope;
        let mut context = sandbox.context();
        context.permit = open_while(permit.clone());
        context.changed = Box::new(move || {
            let job = &jobs(scope)[0];
            if job.state == JobState::Running
                && job
                    .summary
                    .as_deref()
                    .is_some_and(|s| s.starts_with("Repairing a failed check"))
            {
                if stop {
                    cancel(scope, &job.id).unwrap();
                } else {
                    permit.store(false, Ordering::Release);
                }
            }
        });
        sandbox.scenario("repair-twice");
        let draft = sandbox.compose("Codex, fix this", "auto", false);
        let mut req = sandbox.request(&draft);
        req.verify = true;
        req.retry_failed_checks = true;
        let (id, _) = start(context, req).unwrap();
        let job = sandbox.settled(&id);
        assert_eq!(
            job.state,
            if stop {
                JobState::Cancelled
            } else {
                JobState::Failed
            }
        );
        assert_eq!(sandbox.read("visits"), "start\nresume\n");
    }
}

#[test]
fn a_task_waits_while_the_account_has_to_be_checked_and_then_goes_on_once() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    // The login or Pro runs out while the task waits for its limit.
    let permit = Arc::new(Mutex::new(Permit::Open));
    let awake = Arc::new(AtomicBool::new(false));
    let (mut context, clock) = sandbox.clock(RESET - 3600, 0);
    let (now, set) = (permit.clone(), awake.clone());
    context.permit = Box::new(move || *now.lock().unwrap());
    context.keep_awake = Box::new(move |on| set.store(on, Ordering::SeqCst));
    let id = sandbox.keep_going("Codex", "limit-once", context);
    sandbox.waiting(&id);
    let wake = || store().runs[0].child.as_ref().unwrap().wake();
    *permit.lock().unwrap() = Permit::Paused;
    clock.store(RESET + 7200, Ordering::SeqCst);
    wake();
    until(|| job(sandbox.scope, &id).unwrap().summary.as_deref() == Some(runner::CHECK_DUE));
    // Nobody knows for how long.
    assert!(!awake.load(Ordering::SeqCst));
    assert!(job(sandbox.scope, &id).unwrap().state.is_active());
    assert_eq!(sandbox.read("visits"), "start\n");
    *permit.lock().unwrap() = Permit::Open;
    wake();
    assert_eq!(sandbox.settled(&id).state, JobState::Done);
    assert_eq!(sandbox.read("visits"), "start\nresume\n");
}

#[test]
fn stop_ends_a_task_that_waits_for_the_account() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let started = std::time::Instant::now();
    let mut context = sandbox.context();
    context.permit = Box::new(|| Permit::Paused);
    let id = sandbox.keep_going("Codex", "limit-once", context);
    until(|| job(sandbox.scope, &id).unwrap().summary.as_deref() == Some(runner::CHECK_DUE));
    cancel(sandbox.scope, &id).unwrap();
    let stopped = sandbox.settled(&id);
    assert_eq!(stopped.state, JobState::Cancelled);
    assert_eq!(stopped.summary.as_deref(), Some("Cancelled"));
    assert_eq!(sandbox.read("visits"), "");
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn a_task_that_waits_when_pro_ends_stays_in_the_list_and_says_why() {
    let sandbox = Sandbox::new();
    sandbox.install_fixture();
    let open = Arc::new(AtomicBool::new(true));
    let (mut context, _) = sandbox.clock(RESET - 3600, 0);
    context.permit = open_while(open.clone());
    let id = sandbox.keep_going("Codex", "limit-once", context);
    sandbox.waiting(&id);
    open.store(false, Ordering::Release);
    store().runs[0].child.as_ref().unwrap().wake();
    let ended = sandbox.settled(&id);
    assert_eq!((ended.state, ended.limit), (JobState::Failed, None));
    assert_eq!(ended.summary.as_deref(), Some(NEEDS_PRO));
    assert_eq!(sandbox.read("visits"), "start\n");
}
