//! A manual choice binds a native checkout to this login and enabled period.
//! The UI may display its location, but returns only the opaque ID at Start.
use super::folders;
use super::install::{self, Binary};
use super::project::{DISTRUSTED, NO_GIT};
use super::{new_id, project_at, store, Project, Repository, Scope, Store, STALE};
use serde::Serialize;
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "macos")]
#[path = "picker_macos.rs"]
pub(crate) mod macos;
#[cfg(windows)]
#[path = "picker_windows.rs"]
pub(crate) mod windows;

const PREFIX: &str = "chosen:";
const MAX_CHOICES: usize = 32;
/// Folders of earlier chats in the list, besides the ones that are there anyway.
const MOST_EARLIER: usize = 20;
pub(super) const INVALID: &str = "Choose the root of a local Git repository or linked worktree.";
pub(super) const NEEDS_GIT: &str =
    "This folder has no Git, so only a chat can work in it. Choose a Git project.";
pub const UNAVAILABLE: &str = "Could not open the project picker. Try again from Settings.";
pub type Selection = Result<Option<std::path::PathBuf>, String>;

/// Which folders can be chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The root of a Git checkout, for coding tasks and terminals.
    Checkout,
    /// Any folder of the person, for chats.
    Any,
}

/// What the system's own dialog says: the button, and what to do.
impl Kind {
    pub(crate) fn button(self) -> &'static str {
        match self {
            Self::Checkout => "Choose project",
            Self::Any => "Choose folder",
        }
    }

    pub(crate) fn request(self) -> &'static str {
        match self {
            Self::Checkout => "Choose the root folder of a local Git repository or worktree.",
            Self::Any => "Choose the folder to work in.",
        }
    }

    /// The answer to a place that is no folder on this computer.
    #[cfg(target_os = "macos")]
    fn unusable(self) -> &'static str {
        match self {
            Self::Checkout => INVALID,
            Self::Any => folders::NOT_HERE,
        }
    }
}

static OPEN: AtomicBool = AtomicBool::new(false);

/// Held by the modal itself, then its caller through validation. Even an
/// abandoned IPC future cannot open a second dialog over a live one.
pub struct Lease(());

impl Lease {
    pub fn acquire() -> Result<Self, String> {
        OPEN.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map(|_| Self(()))
            .map_err(|_| "Finish choosing the current project first.".into())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::Release);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct ProjectOption {
    #[serde(flatten)]
    pub project: Project,
    /// Full path for the user's review, never appended to the task text.
    pub detail: String,
    /// It is the root of a Git checkout.
    pub git: bool,
}

#[derive(Clone)]
pub(super) struct Checkout {
    pub id: String,
    pub repo: Repository,
}

impl Checkout {
    pub fn project(&self) -> Project {
        Project {
            id: self.id.clone(),
            name: project_at(&self.repo.dir).name,
        }
    }

    /// The chosen folder as it is now, unless another one took its place. For a
    /// chat it stays the same when Git comes to it or goes.
    fn now(&self) -> Option<Self> {
        let repo = Repository::look(&self.repo.dir)?;
        repo.same_folder(&self.repo).then(|| Self {
            id: self.id.clone(),
            repo,
        })
    }

    fn option(&self) -> ProjectOption {
        ProjectOption {
            project: self.project(),
            detail: self.repo.dir.to_string_lossy().into_owned(),
            git: self.repo.git,
        }
    }
}

#[derive(Default)]
pub(super) struct Choices {
    scope: Option<Scope>,
    selected: Vec<Checkout>,
}

impl Choices {
    fn for_scope(&self, scope: Scope) -> &[Checkout] {
        if self.scope == Some(scope) {
            &self.selected
        } else {
            &[]
        }
    }

    pub fn supersede(&mut self, scope: Scope) {
        if self.scope.is_none_or(|old| old.epoch < scope.epoch) {
            self.scope = Some(scope);
            self.selected.clear();
        }
    }
}

pub(crate) struct Picked(Repository);

/// Check the exact folder selected in the native dialog. Never search an
/// enclosing directory when the user selected an ordinary subfolder.
pub(crate) fn validate(path: &Path) -> Result<Picked, String> {
    validate_with(path, install::git())
}

/// Whether the person can read where a folder is.
fn can_be_shown(path: &Path) -> bool {
    let hidden =
        |c: char| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    path.to_str().is_some_and(|path| !path.contains(hidden))
}

pub(super) fn validate_with(path: &Path, git: Option<Binary>) -> Result<Picked, String> {
    if !can_be_shown(path) {
        return Err(INVALID.into());
    }
    let repo = Repository::snapshot(path).ok_or_else(|| match validate_any_with(path, None) {
        Ok(_) => NEEDS_GIT,
        Err(_) => INVALID,
    })?;
    repo.check_with(git)
        .map_err(|reason| match reason.as_str() {
            NO_GIT | DISTRUSTED => reason,
            _ => INVALID.into(),
        })?;
    Ok(Picked(repo))
}

/// The same for a chat. It takes a folder without Git, and one with Git also
/// where Git itself is missing.
pub(super) fn validate_any_with(path: &Path, git: Option<Binary>) -> Result<Picked, String> {
    if !can_be_shown(path) {
        return Err(folders::NAME.into());
    }
    if let Some(reason) = folders::refused(path) {
        return Err(reason.into());
    }
    let repo = Repository::look(path).ok_or(folders::BROKEN_GIT)?;
    check_any(&repo, git)?;
    Ok(Picked(repo))
}

fn check_any(repo: &Repository, git: Option<Binary>) -> Result<(), String> {
    repo.check_with(git)
        .or_else(|reason| match reason.as_str() {
            NO_GIT => Ok(()),
            DISTRUSTED => Err(reason),
            _ if repo.git => Err(folders::BROKEN_GIT.into()),
            _ => Err(folders::CHANGED.into()),
        })
}

/// Used before opening a dialog and again at publication. A consumed or
/// evicted card cannot silently add a checkout to a different draft.
fn draft_index(s: &Store, scope: Scope, id: Option<&str>) -> Result<Option<usize>, String> {
    if s.revision != scope.revision || s.choices.scope.is_some_and(|who| who.epoch > scope.epoch) {
        return Err(STALE.into());
    }
    id.map(|id| {
        s.drafts
            .iter()
            .position(|p| p.scope == scope && p.draft.draft_id == id)
            .ok_or_else(|| STALE.to_owned())
    })
    .transpose()
}

pub fn ready(scope: Scope, draft: Option<&str>) -> Result<(), String> {
    draft_index(&store(), scope, draft).map(|_| ())
}

/// Run away from the UI thread. Check access before touching the selected
/// folder, before publishing it, and before returning any path to the UI.
pub fn finish(
    scope: Scope,
    draft: Option<&str>,
    kind: Kind,
    selection: Selection,
    mut authorize: impl FnMut() -> Result<(), String>,
) -> Result<Option<ProjectOption>, String> {
    authorize()?;
    ready(scope, draft)?;
    let Some(path) = selection? else {
        return Ok(None);
    };
    let picked = match kind {
        Kind::Checkout => validate(&path)?,
        Kind::Any => validate_any_with(&path, install::git())?,
    };
    authorize()?;
    let option = remember(scope, draft, picked)?;
    authorize()?;
    Ok(Some(option))
}

pub(crate) fn remember(
    scope: Scope,
    draft: Option<&str>,
    Picked(repo): Picked,
) -> Result<ProjectOption, String> {
    let mut s = store();
    let index = draft_index(&s, scope, draft)?;
    s.choices.supersede(scope);
    let choices = &mut s.choices.selected;
    let checkout = if let Some(existing) = choices.iter().find(|c| c.repo == repo) {
        existing.clone()
    } else {
        // Never rebind a previously issued ID to a replacement checkout.
        choices.retain(|c| !c.repo.same_location(&repo));
        if choices.len() >= MAX_CHOICES {
            return Err("You can keep up to 32 extra projects in this session.".into());
        }
        let selected = Checkout {
            id: format!("{PREFIX}{}", new_id("project")),
            repo,
        };
        choices.push(selected.clone());
        selected
    };
    if let Some(index) = index {
        let projects = &mut s.drafts[index].projects;
        projects.retain(|p| !p.repo.same_location(&checkout.repo));
        projects.push(checkout.clone());
    }
    Ok(checkout.option())
}

/// Merge already discovered checkouts with explicit choices. Never use an
/// explicit directory as a discovery root or scan its siblings.
pub fn list(scope: Option<Scope>, discovered: Vec<Project>) -> Vec<ProjectOption> {
    list_of(Kind::Checkout, scope, discovered)
}

pub(super) fn list_of(
    kind: Kind,
    scope: Option<Scope>,
    discovered: Vec<Project>,
) -> Vec<ProjectOption> {
    let mut result: Vec<_> = scope.map_or_else(Vec::new, |scope| {
        let choices = store().choices.for_scope(scope).to_vec();
        choices
            .iter()
            .filter(|chosen| kind == Kind::Any || chosen.repo.git)
            .map(|chosen| match kind {
                Kind::Checkout => chosen.option(),
                Kind::Any => chosen.now().as_ref().unwrap_or(chosen).option(),
            })
            .collect()
    });
    let mut seen: HashSet<_> = result
        .iter()
        .map(|p| Path::new(&p.detail).to_owned())
        .collect();
    for project in discovered {
        if !seen.insert(Path::new(&project.id).to_owned()) {
            continue;
        }
        result.push(ProjectOption {
            detail: project.id.clone(),
            project,
            git: true,
        });
    }
    result
}

/// All that a new chat can work in: what was chosen since the sign-in, then the
/// folders of `earlier` chats, then the projects. The person chose those folders
/// too, but the choices are forgotten when Keebye closes.
pub(crate) fn for_chats(
    scope: Option<Scope>,
    discovered: Vec<Project>,
    earlier: &[String],
) -> Vec<ProjectOption> {
    let mut all = list_of(Kind::Any, scope, discovered);
    let chosen = |one: &&ProjectOption| one.project.id.starts_with(PREFIX);
    let at = all.iter().take_while(chosen).count();
    let again: Vec<_> = earlier
        .iter()
        .filter(|path| !all.iter().any(|one| one.detail == **path))
        // Like for the projects, no program is started for a list.
        .filter_map(|path| validate_any_with(Path::new(path), None).ok())
        .map(|Picked(repo)| ProjectOption {
            project: project_at(&repo.dir),
            detail: repo.dir.to_string_lossy().into_owned(),
            git: repo.git,
        })
        .take(MOST_EARLIER)
        .collect();
    all.splice(at..at, again);
    all
}

/// A folder that one of Factory's terminals or a chat works in.
#[derive(Clone)]
pub(crate) struct Folder(Repository);

impl Folder {
    pub fn dir(&self) -> &Path {
        &self.0.dir
    }

    pub fn name(&self) -> String {
        project_at(&self.0.dir).name
    }

    pub fn git(&self) -> bool {
        self.0.git
    }

    /// The same check as before a coding task, and again before a restart.
    pub fn check(&self) -> Result<(), String> {
        self.0.check()
    }
}

/// `wanted` is the ID or the path of something in [`for_chats`]. Any other path
/// is refused, so a page cannot name a folder of its own.
pub(crate) fn folder(
    kind: Kind,
    scope: Scope,
    wanted: &str,
    earlier: &[String],
) -> Result<Folder, String> {
    folder_in(kind, scope, wanted, super::projects(), earlier)
}

pub(super) fn folder_in(
    kind: Kind,
    scope: Scope,
    wanted: &str,
    discovered: Vec<Project>,
    earlier: &[String],
) -> Result<Folder, String> {
    let gone = match kind {
        Kind::Checkout => "This project is no longer in the list. Choose it again.",
        Kind::Any => "This folder is no longer in the list. Choose it again.",
    };
    let listed = list_of(Kind::Any, Some(scope), discovered)
        .into_iter()
        .find(|option| option.project.id == wanted || option.detail == wanted);
    let Some(option) = listed else {
        let path = earlier.iter().find(|path| *path == wanted).ok_or(gone)?;
        return match kind {
            Kind::Checkout => reopen(Path::new(path)),
            Kind::Any => reopen_any(Path::new(path)),
        };
    };
    if kind == Kind::Checkout && !option.git {
        return Err(NEEDS_GIT.into());
    }
    let checkout = snapshots_of(kind, scope, &[option.project]);
    let repo = checkout.into_iter().next();
    let repo = repo.ok_or(folders::CHANGED)?.repo;
    match kind {
        Kind::Checkout => repo.check()?,
        Kind::Any => check_any(&repo, install::git())?,
    }
    Ok(Folder(repo))
}

/// The folder of a run that was open when Keebye was closed. The path has to
/// come from Keebye's own record: the list forgets what was chosen by hand.
pub(crate) fn reopen(path: &Path) -> Result<Folder, String> {
    validate(path).map(|Picked(repo)| Folder(repo))
}

/// The same for the folder of a chat, when a new one is to work there too.
pub(super) fn reopen_any(path: &Path) -> Result<Folder, String> {
    validate_any_with(path, install::git()).map(|Picked(repo)| Folder(repo))
}

/// The folder of a chat that goes on.
pub(crate) fn reopen_in_chat(path: &Path) -> Result<Folder, String> {
    reopen_any(path).map_err(folders::in_chat)
}

/// The draft stores immutable identities, not a path looked up again at
/// start. An explicit choice must still match its original snapshot.
pub(super) fn snapshots(scope: Scope, projects: &[Project]) -> Vec<Checkout> {
    snapshots_of(Kind::Checkout, scope, projects)
}

fn snapshots_of(kind: Kind, scope: Scope, projects: &[Project]) -> Vec<Checkout> {
    let look = |path: &Path| match kind {
        Kind::Checkout => Repository::snapshot(path),
        Kind::Any => Repository::look(path),
    };
    let choices = store().choices.for_scope(scope).to_vec();
    projects
        .iter()
        .filter_map(|project| {
            if project.id.starts_with(PREFIX) {
                let picked = choices.iter().find(|c| c.id == project.id)?;
                let now = picked.now()?;
                // A terminal or a task gets the very checkout that was chosen.
                return (kind == Kind::Any || now.repo == picked.repo && now.repo.git)
                    .then_some(now);
            }
            Some(Checkout {
                id: project.id.clone(),
                repo: look(Path::new(&project.id))?,
            })
        })
        .collect()
}

pub fn draft_detail(draft: &super::Draft) -> Option<String> {
    let id = &draft.project.as_ref()?.id;
    let s = store();
    let prepared = s
        .drafts
        .iter()
        .find(|p| p.draft.draft_id == draft.draft_id)?;
    prepared
        .projects
        .iter()
        .find(|c| c.id == *id)?
        .repo
        .dir
        .to_str()
        .map(str::to_owned)
}
