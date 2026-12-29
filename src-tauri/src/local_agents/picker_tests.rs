//! No dialogs. Each test uses only the sandbox's synthetic local Git roots.
use super::*;
use crate::local_agents::picker::{self, Kind};

fn extra(sandbox: &Sandbox, name: &str) -> PathBuf {
    let path = sandbox.root.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    init(&path);
    path
}

#[test]
fn cancel_reentry_and_access_loss_do_not_authorize_a_folder() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let lease = picker::Lease::acquire().unwrap();
    assert!(picker::Lease::acquire().is_err());
    assert!(
        picker::finish(who, None, Kind::Checkout, Ok(None), || Ok(()))
            .unwrap()
            .is_none()
    );
    drop(lease);
    let _next = picker::Lease::acquire().unwrap();
    let path = PathBuf::from(&sandbox.project.id);
    for denied_at in [1, 2] {
        let mut checks = 0;
        let denied = picker::finish(who, None, Kind::Checkout, Ok(Some(path.clone())), || {
            checks += 1;
            if checks == denied_at {
                return Err("access changed".into());
            }
            Ok(())
        });
        assert!(denied.is_err());
        assert!(picker::list(Some(who), vec![]).is_empty());
    }
    let mut checks = 0;
    let stale = picker::finish(who, None, Kind::Checkout, Ok(Some(path)), || {
        checks += 1;
        if checks == 3 {
            revoke();
            return Err("access changed".into());
        }
        Ok(())
    });
    assert!(stale.is_err());
    assert!(picker::list(Some(scope(71)), vec![]).is_empty());
    assert!(jobs(who).is_empty());
}

#[test]
fn chosen_folder_is_scoped_to_the_reviewed_card_and_not_a_webview_path() {
    let sandbox = Sandbox::new();
    let folder = extra(&sandbox, "nested/My Project");
    let draft = sandbox.compose("Review this", "auto", false);
    let older = sandbox.compose("Review something else", "auto", false);
    let who = sandbox.scope;
    let chosen = picker::remember(
        who,
        Some(&draft.draft_id),
        picker::validate(&folder).unwrap(),
    )
    .unwrap();
    assert!(chosen.project.id.starts_with("chosen:"));
    assert!(!chosen.project.id.contains("nested"));
    assert_eq!(chosen.project.name, "My Project");
    assert_eq!(Path::new(&chosen.detail), folder);
    assert!(jobs(who).is_empty());
    // Neither arbitrary paths nor previously issued drafts gain access.
    let mut request = sandbox.request(&draft);
    request.project_id = &chosen.detail;
    assert!(reserve(who, request).is_err());
    let mut request = sandbox.request(&older);
    request.project_id = &chosen.project.id;
    assert!(reserve(who, request).is_err());
    let mut request = sandbox.request(&draft);
    request.project_id = &chosen.project.id;
    let Reserved { id, prompt, .. } = reserve(who, request).unwrap();
    assert_eq!(prompt, "Review this");
    let s = store();
    let run = s.runs.iter().find(|r| r.job.id == id).unwrap();
    assert_eq!(run.project.dir, folder);
    assert_eq!(run.autonomy, "read");
    drop(s);
    assert!(picker::ready(who, Some(&draft.draft_id)).is_err());
}

#[test]
fn duplicate_labels_reuse_only_the_same_native_checkout() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let a = extra(&sandbox, "one/shared");
    let b = extra(&sandbox, "two/shared");
    let pick = |path| picker::remember(who, None, picker::validate(path).unwrap()).unwrap();
    let first = pick(&a);
    let second = pick(&b);
    assert_eq!(first.project.name, second.project.name);
    assert_ne!(first.project.id, second.project.id);
    assert_eq!(first.project.id, pick(&a).project.id);
    let list = picker::list(Some(who), vec![project_at(&a)]);
    assert_eq!(list.len(), 2);
    assert_ne!(list[0].detail, list[1].detail);
    let row = serde_json::to_value(&list[0]).unwrap();
    assert_eq!(row["id"], first.project.id);
    assert_eq!(row["name"], "shared");
    assert_eq!(row["detail"], first.detail);
    assert_eq!(row["git"], true);
    let projects: Vec<_> = list.into_iter().map(|p| p.project).collect();
    assert_eq!(
        keebye_core::tasks::project_hint("Review shared", &projects, None, None),
        None
    );
    let draft = prepare(
        "Check this",
        Some(&second.project.id),
        &projects,
        "auto",
        who,
        None,
        install::Installed {
            claude: Some(install::Binary::native(sandbox.root.join("fixture"))),
            codex: None,
            path: None,
        },
    )
    .unwrap();
    assert_eq!(picker::draft_detail(&draft), Some(second.detail));
    assert_eq!(draft.project.as_ref(), Some(&second.project));
    assert!(jobs(who).is_empty());
}

#[test]
fn account_changes_and_switching_off_invalidate_open_selections() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let folder = Path::new(&sandbox.project.id);
    let valid = || picker::validate(folder).unwrap();
    assert!(picker::remember(who, Some("missing"), valid()).is_err());
    assert!(picker::list(Some(who), vec![]).is_empty());
    picker::remember(who, None, valid()).unwrap();
    assert!(picker::list(None, vec![]).is_empty());
    let next = scope(72);
    assert!(picker::list(Some(next), vec![]).is_empty());
    let waiting = valid();
    revoke_superseded(next);
    assert!(picker::remember(who, None, waiting).is_err());
    assert!(picker::list(Some(who), vec![]).is_empty());
    picker::remember(next, None, valid()).unwrap();
    let waiting = valid();
    revoke();
    assert!(picker::remember(next, None, waiting).is_err());
    assert!(picker::list(Some(scope(72)), vec![]).is_empty());
}

#[test]
fn replacement_at_the_same_path_never_reuses_an_approved_id() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let path = extra(&sandbox, "replace");
    let pick = || picker::remember(who, None, picker::validate(&path).unwrap()).unwrap();
    let old = pick();
    fs::rename(&path, sandbox.root.join("previous")).unwrap();
    init(&path);
    assert!(picker::snapshots(who, std::slice::from_ref(&old.project)).is_empty());
    assert_ne!(pick().project.id, old.project.id);
    assert_eq!(picker::list(Some(who), vec![]).len(), 1);
}

#[test]
fn replacing_only_the_git_directory_invalidates_an_approved_choice() {
    let sandbox = Sandbox::new();
    let path = extra(&sandbox, "checkout");
    let other = extra(&sandbox, "another");
    let who = sandbox.scope;
    let pick = || picker::remember(who, None, picker::validate(&path).unwrap()).unwrap();
    let old = pick();
    fs::rename(path.join(".git"), path.join("original")).unwrap();
    fs::rename(other.join(".git"), path.join(".git")).unwrap();
    assert!(picker::snapshots(who, std::slice::from_ref(&old.project)).is_empty());
    assert_ne!(pick().project.id, old.project.id);
}

#[test]
fn a_terminal_opens_only_in_a_listed_folder_that_is_still_the_same() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let path = extra(&sandbox, "chosen");
    let chosen = picker::remember(who, None, picker::validate(&path).unwrap()).unwrap();
    let discovered = || vec![sandbox.project.clone()];
    let folder = |wanted: &str| picker::folder_in(Kind::Checkout, who, wanted, discovered(), &[]);
    for (wanted, dir) in [
        (&chosen.project.id, &chosen.detail),
        (&chosen.detail, &chosen.detail),
        (&sandbox.project.id, &sandbox.project.id),
    ] {
        let found = folder(wanted).unwrap();
        assert_eq!(found.dir(), Path::new(dir));
        assert!(found.check().is_ok());
    }
    assert_eq!(folder(&chosen.detail).unwrap().name(), "chosen");
    let nested = path.join("nested");
    fs::create_dir(&nested).unwrap();
    for other in [&nested, &sandbox.root, Path::new("")] {
        assert!(folder(&other.to_string_lossy()).is_err());
    }
    // Another checkout took its place after the terminal was opened.
    let open = folder(&chosen.detail).unwrap();
    fs::rename(&path, sandbox.root.join("previous")).unwrap();
    init(&path);
    assert!(open.check().is_err());
    assert!(folder(&chosen.detail).is_err());
}

#[test]
fn require_an_actual_top_level_git_checkout() {
    let sandbox = Sandbox::new();
    let nested = Path::new(&sandbox.project.id).join("nested");
    fs::create_dir(&nested).unwrap();
    let fake = sandbox.root.join("plain");
    fs::create_dir_all(fake.join(".git")).unwrap();
    for path in [sandbox.root.as_path(), &nested, &fake, Path::new(".")] {
        assert!(picker::validate(path).is_err());
    }
    let misleading = extra(&sandbox, "repo\u{202e}txt");
    assert!(picker::validate(&misleading).is_err());
    #[cfg(unix)]
    {
        let alias = sandbox.root.join("alias");
        std::os::unix::fs::symlink(&sandbox.project.id, &alias).unwrap();
        assert!(picker::validate(&alias).is_err());
    }
}

#[test]
fn a_problem_with_git_itself_is_not_blamed_on_the_folder() {
    let sandbox = Sandbox::new();
    let path = Path::new(&sandbox.project.id);
    let repo = Repository::snapshot(path).unwrap();
    let reason = |git: Option<install::Binary>| {
        let picked = picker::validate_with(path, git.clone()).err();
        // A project from the list gives the same reason when the task starts.
        assert_eq!(repo.check_with(git).err(), picked);
        picked
    };
    assert_eq!(reason(install::git()), None);
    assert_eq!(reason(None).as_deref(), Some(project::NO_GIT));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // The real Git, made to think that the folder has another owner.
        let git = sandbox.root.join("git");
        let real = install::git().unwrap().program;
        let script = format!(
            "#!/bin/sh\nGIT_TEST_ASSUME_DIFFERENT_OWNER=1 exec '{}' \"$@\"\n",
            real.display()
        );
        fs::write(&git, script).unwrap();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
        let git = install::Binary::native(git);
        assert_eq!(reason(Some(git)).as_deref(), Some(project::DISTRUSTED));
    }
}

#[test]
fn linked_worktree_stays_distinct_from_its_main_checkout() {
    let sandbox = Sandbox::new();
    let checkout = Path::new(&sandbox.project.id);
    let linked = sandbox.root.join("linked tree");
    let git = |args: &[&str]| {
        let mut git = install::git().unwrap().command();
        command::isolate_git(&mut git);
        assert!(git
            .current_dir(checkout)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", sandbox.root.join("no-config"))
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid"
            ])
            .args(args)
            .status()
            .unwrap()
            .success());
    };
    git(&["commit", "--quiet", "--allow-empty", "-m", "fixture"]);
    git(&[
        "worktree",
        "add",
        "--quiet",
        "--detach",
        linked.to_str().unwrap(),
    ]);
    assert!(linked.join(".git").is_file());
    let who = sandbox.scope;
    let first = picker::remember(who, None, picker::validate(checkout).unwrap()).unwrap();
    let second = picker::remember(who, None, picker::validate(&linked).unwrap()).unwrap();
    assert_ne!(first.project.id, second.project.id);
    assert_eq!(Path::new(&second.detail), linked);
    // Rewrite the same file without replacing its inode.
    let marker = linked.join(".git");
    let mut contents = fs::read(&marker).unwrap();
    contents.extend_from_slice(b"\n");
    fs::write(marker, contents).unwrap();
    assert!(picker::snapshots(who, &[second.project]).is_empty());
}

#[test]
fn a_chat_works_in_any_folder_of_the_person() {
    let sandbox = Sandbox::new();
    let papers = sandbox.root.join("My papers");
    fs::create_dir(&papers).unwrap();
    let nested = Path::new(&sandbox.project.id).join("nested");
    fs::create_dir(&nested).unwrap();
    for (path, git) in [
        (&*papers, false),
        (&*nested, false),
        (Path::new(&sandbox.project.id), true),
    ] {
        let folder = picker::reopen_any(path).unwrap();
        assert_eq!((folder.dir(), folder.git()), (path, git));
        // Coding tasks and terminals keep to repositories.
        assert_eq!(picker::reopen(path).is_ok(), git);
    }
}

#[test]
fn a_chat_that_has_begun_does_not_ask_for_another_folder() {
    let sandbox = Sandbox::new();
    let gone = picker::reopen_in_chat(&sandbox.root.join("gone")).err();
    let says =
        "This folder is no longer there. Put it back, or start a new chat with another folder.";
    assert_eq!(gone.as_deref(), Some(says));
    let home = picker::reopen_in_chat(&dirs::home_dir().unwrap()).err();
    assert!(home.unwrap().ends_with("You can do that in a new chat."));
}

#[test]
fn a_folder_that_no_chat_gets_has_its_own_reason() {
    use folders::{BROKEN_GIT, HOME, MISSING, NAME, SYSTEM};
    let sandbox = Sandbox::new();
    let make = |name: &str| {
        let path = sandbox.root.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    };
    let home = dirs::home_dir().unwrap();
    let mut refused = vec![
        (home.clone(), HOME),
        (home.parent().unwrap().to_owned(), HOME),
        (sandbox.root.join("gone"), MISSING),
        (make("papers\u{202e}txt"), NAME),
        (make("fake/.git").parent().unwrap().to_owned(), BROKEN_GIT),
        (home.ancestors().last().unwrap().to_owned(), SYSTEM),
    ];
    #[cfg(unix)]
    {
        let link = sandbox.root.join("link");
        std::os::unix::fs::symlink(make("papers"), &link).unwrap();
        refused.push((link, folders::NOT_HERE));
    }
    #[cfg(target_os = "macos")]
    for path in ["/usr", "/usr/bin", "/private", "/private/etc", "/Volumes"] {
        refused.push((path.into(), SYSTEM));
    }
    #[cfg(windows)]
    refused.push((std::env::var_os("SystemRoot").unwrap().into(), SYSTEM));
    for (path, reason) in refused {
        let said = picker::reopen_any(&path).err();
        assert_eq!(said.as_deref(), Some(reason), "{}", path.display());
    }
    assert!(picker::reopen_any(Path::new("papers")).is_err());
}

#[test]
fn a_chat_needs_no_git_program_for_a_repository() {
    let sandbox = Sandbox::new();
    let path = Path::new(&sandbox.project.id);
    assert!(picker::validate_any_with(path, None).is_ok());
    assert!(picker::validate_with(path, None).is_err());
}

#[test]
fn a_folder_without_git_is_for_chats_only() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let papers = sandbox.root.join("My papers");
    fs::create_dir(&papers).unwrap();
    let choose = |kind| picker::finish(who, None, kind, Ok(Some(papers.clone())), || Ok(()));
    // It says what is missing, and only of a folder that a chat could take.
    assert_eq!(
        choose(Kind::Checkout).err().as_deref(),
        Some(picker::NEEDS_GIT)
    );
    for path in [dirs::home_dir().unwrap(), sandbox.root.join("gone")] {
        let refused = picker::validate(&path).err();
        assert_eq!(refused.as_deref(), Some(picker::INVALID));
    }
    let chosen = choose(Kind::Any).unwrap().unwrap();
    assert!(chosen.project.id.starts_with("chosen:"));
    assert_eq!((&*chosen.project.name, chosen.git), ("My papers", false));
    let discovered = || vec![sandbox.project.clone()];
    let listed = |kind| -> Vec<_> {
        let list = picker::list_of(kind, Some(who), discovered());
        list.into_iter()
            .map(|one| (one.project.id, one.git))
            .collect()
    };
    let project = (sandbox.project.id.clone(), true);
    assert_eq!(listed(Kind::Checkout), std::slice::from_ref(&project));
    assert_eq!(
        listed(Kind::Any),
        [(chosen.project.id.clone(), false), project]
    );
    let folder = |kind, wanted: &str| picker::folder_in(kind, who, wanted, discovered(), &[]);
    for wanted in [&chosen.project.id, &chosen.detail] {
        assert_eq!(folder(Kind::Any, wanted).unwrap().dir(), papers);
        // A terminal says what it needs, and not that the folder is gone.
        let refused = folder(Kind::Checkout, wanted).err();
        assert_eq!(refused.as_deref(), Some(picker::NEEDS_GIT));
    }
    // Not even a page that knows its ID gets a task into it.
    assert!(picker::snapshots(who, std::slice::from_ref(&chosen.project)).is_empty());
    let draft = sandbox.compose("Fix this", "auto", false);
    let mut request = sandbox.request(&draft);
    request.project_id = &chosen.project.id;
    assert!(reserve(who, request).is_err());
    // A path that nobody chose is none, and nor is another folder in its place.
    let other = sandbox.root.join("other");
    fs::create_dir(&other).unwrap();
    assert!(folder(Kind::Any, other.to_str().unwrap()).is_err());
    fs::rename(&papers, sandbox.root.join("previous")).unwrap();
    fs::rename(&other, &papers).unwrap();
    assert!(folder(Kind::Any, &chosen.project.id).is_err());
}

#[test]
fn a_folder_of_an_earlier_chat_needs_no_second_choice() {
    use folders::{HOME, MISSING};
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let text = |path: &Path| path.to_str().unwrap().to_owned();
    let make = |name: String| {
        let path = sandbox.root.join(name);
        fs::create_dir(&path).unwrap();
        text(&path)
    };
    let papers = make("My papers".into());
    let gone = text(&sandbox.root.join("gone"));
    let home = text(&dirs::home_dir().unwrap());
    let project = &sandbox.project.id;
    let earlier = [&papers, &gone, &home, project].map(String::clone);
    let discovered = || vec![sandbox.project.clone()];
    let listed = |earlier: &[String]| -> Vec<_> {
        let list = picker::for_chats(Some(who), discovered(), earlier);
        list.into_iter()
            .map(|one| (one.project.id, one.git))
            .collect()
    };
    // One that is gone or refused is left out, and none comes twice.
    let known = (project.clone(), true);
    assert_eq!(listed(&earlier), [(papers.clone(), false), known.clone()]);
    let folder = |wanted: &str, earlier: &[String]| {
        let found = picker::folder_in(Kind::Any, who, wanted, discovered(), earlier);
        found.map(|folder| (text(folder.dir()), folder.git()))
    };
    assert_eq!(folder(&papers, &earlier), Ok((papers.clone(), false)));
    assert_eq!(folder(&gone, &earlier), Err(MISSING.into()));
    assert_eq!(folder(&home, &earlier), Err(HOME.into()));
    // A terminal opens there too, where it has Git.
    let site = sandbox.root.join("site");
    init(&site);
    let terminal = |wanted: &str| {
        let earlier = [papers.clone(), text(&site)];
        picker::folder_in(Kind::Checkout, who, wanted, discovered(), &earlier)
    };
    assert_eq!(terminal(&text(&site)).unwrap().dir(), site);
    let refused = terminal(&papers).err();
    assert_eq!(refused.as_deref(), Some(picker::NEEDS_GIT));
    // Without such a chat it is a path that a page made up.
    assert!(folder(&papers, &[]).is_err());
    // Chosen again, it is still one folder, also for a page with the old list.
    let path = Some(PathBuf::from(&papers));
    let chosen = picker::finish(who, None, Kind::Any, Ok(path), || Ok(()));
    let chosen = chosen.unwrap().unwrap().project.id;
    assert_eq!(listed(&earlier), [(chosen, false), known]);
    assert!(folder(&papers, &earlier).is_ok());
    // The ones used last are enough.
    let many: Vec<_> = (0..23).map(|n| make(format!("folder {n}"))).collect();
    let listed = listed(&many);
    assert_eq!(listed.len(), 22);
    assert_eq!((&listed[1].0, &listed[20].0), (&many[0], &many[19]));
}

#[test]
fn a_chosen_folder_stays_the_same_when_git_comes_or_goes() {
    let sandbox = Sandbox::new();
    let who = sandbox.scope;
    let papers = sandbox.root.join("My papers");
    fs::create_dir(&papers).unwrap();
    let choose = |kind| {
        let chosen = picker::finish(who, None, kind, Ok(Some(papers.clone())), || Ok(()));
        chosen.unwrap().unwrap().project.id
    };
    let folder = |kind, wanted: &str| picker::folder_in(kind, who, wanted, Vec::new(), &[]);
    let listed = |kind| -> Vec<_> {
        let list = picker::list_of(kind, Some(who), Vec::new());
        list.into_iter()
            .map(|one| (one.project.id, one.git))
            .collect()
    };
    let id = choose(Kind::Any);
    let other = sandbox.root.join("other");
    init(&other);
    fs::rename(other.join(".git"), papers.join(".git")).unwrap();
    assert_eq!(listed(Kind::Any), [(id.clone(), true)]);
    assert!(folder(Kind::Any, &id).unwrap().git());
    // A terminal gets only the checkout that was chosen, and says so.
    assert!(listed(Kind::Checkout).is_empty());
    let refused = folder(Kind::Checkout, &id).err();
    assert_eq!(refused.as_deref(), Some(folders::CHANGED));
    let id = choose(Kind::Checkout);
    assert!(folder(Kind::Checkout, &id).is_ok());
    fs::remove_dir_all(papers.join(".git")).unwrap();
    assert_eq!(listed(Kind::Any), [(id.clone(), false)]);
    assert!(!folder(Kind::Any, &id).unwrap().git());
    let refused = folder(Kind::Checkout, &id).err();
    assert_eq!(refused.as_deref(), Some(picker::NEEDS_GIT));
}
