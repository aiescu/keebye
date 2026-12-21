//! Exercise the real in-memory queue, project validation and subprocess path.
//! No tests use installed agent binaries, credentials, or a user's checkout.
use super::*;
use std::fs;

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
        let binary = install::Binary::native(
            self.root
                .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
        );
        prepare(
            task,
            Some(&self.project.id),
            std::slice::from_ref(&self.project),
            agent,
            self.scope,
            pending,
            install::Installed {
                claude: Some(binary.clone()),
                codex: Some(binary),
                path: None,
            },
        )
        .unwrap()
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
    let (id, _, _) = reserve(who, sandbox.request(&d)).unwrap();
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
    request.autonomy = Some("edit");
    assert!(request.level(&read).is_err());
    request.autonomy = None;
    assert_eq!(request.level(&read).unwrap(), "read");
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
