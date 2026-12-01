//! Run one spoken task through AI Factory (the local coding agents) without
//! the app: compose, start, and follow the job until it settles. With
//! `--answer`, a job that ends on a question is answered once. With
//! `--route`, once the job settles the given speech goes through the Factory
//! gesture's routing (`factory_tasks::route_to_local_job`): to the job it
//! names or the one waiting, or reported as a new task. Each time a run
//! settles the spoken alert line is printed; `--speak` also says it.
//!
//! ```text
//! cargo run -p keebye --example ai_factory_probe -- "fix the add function" --cwd /path/to/repo
//! KEEBYE_CODEX_HOME=~/.codex-2 cargo run -p keebye --example ai_factory_probe -- "with codex, fix add" --cwd . --answer "yes"
//! KEEBYE_CODEX_HOME=~/.codex-2 cargo run -p keebye --example ai_factory_probe -- "with codex, fix add" --cwd . --route "tell demo repo, also add a docstring"
//! cargo run -p keebye --example ai_factory_probe -- --route-only "tell calc: yes"   # routing and alert text, no agent
//! ```
//!
//! Prints one JSON line per change and per activity line. Runs real agents
//! in the given folder. `KEEBYE_TASK_AGENT` (`auto`, `claude`, `codex`)
//! stands in for the `task_agent` setting.

use std::path::PathBuf;
use std::time::Duration;

use keebye_core::task_alerts::alert_line;
use keebye_core::task_routing::{route, JobRef, Route};
use keebye_core::tasks::JobState;
use keebye_lib::factory_tasks::{self, block_on, Endpoint, Routed};
use keebye_lib::local_agents;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut text = None;
    let mut cwd = None;
    let mut answer = None;
    let mut routed = None;
    let mut route_only = None;
    let mut speak = false;
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--cwd" => cwd = it.next().map(PathBuf::from),
            "--answer" => answer = it.next(),
            "--route" => routed = it.next(),
            "--route-only" => route_only = it.next(),
            "--speak" => speak = true,
            _ => text = Some(arg),
        }
    }
    local_agents::set_voice_alerts(speak);
    if let Some(speech) = route_only {
        route_offline(&speech);
        return;
    }
    let Some(text) = text else {
        eprintln!(
            "usage: ai_factory_probe <text> [--cwd <dir>] [--answer <text>] [--route <speech>] [--speak]\n       ai_factory_probe --route-only <speech>"
        );
        std::process::exit(2);
    };
    let endpoint = factory_tasks::discover().expect("no target");
    println!("{}", serde_json::json!({ "target": endpoint.name() }));
    let composed = block_on(factory_tasks::compose_with_hint(
        &endpoint,
        &text,
        cwd.as_deref(),
        None,
        &std::env::var("KEEBYE_TASK_AGENT").unwrap_or_else(|_| "auto".to_string()),
    ))
    .expect("compose");
    println!("{}", serde_json::to_string(&composed).unwrap());
    let started = block_on(endpoint.start(&composed.draft.draft_id, None, None)).expect("start");
    println!("{}", serde_json::to_string(&started).unwrap());
    follow(&endpoint, &started.job_id, answer.as_deref());

    if let Some(speech) = routed {
        if endpoint != Endpoint::Local {
            eprintln!("--route only applies to AI Factory's local jobs");
            return;
        }
        match factory_tasks::route_to_local_job(&speech, "edit") {
            Routed::Sent { job_id, label } => {
                println!(
                    "{}",
                    serde_json::json!({ "routed": { "job_id": job_id, "label": label } })
                );
                follow(&endpoint, &job_id, None);
            }
            Routed::Refused(why) => println!("{}", serde_json::json!({ "refused": why })),
            Routed::New(text) => println!("{}", serde_json::json!({ "new_task": text })),
        }
    }
}

/// Follow a job until it settles (or waits), answering once with `answer`.
fn follow(endpoint: &Endpoint, job_id: &str, answer: Option<&str>) {
    let mut last = String::new();
    let mut answered = false;
    let mut since = 0;
    let mut before = JobState::Running;
    loop {
        std::thread::sleep(Duration::from_millis(500));
        let page = endpoint.activity(job_id, since).expect("activity");
        for line in &page.lines {
            println!("{}", serde_json::json!({ "activity": line }));
        }
        since = page.next;
        let job = block_on(endpoint.job(job_id)).expect("job");
        let now = serde_json::to_string(&job).unwrap();
        if now != last {
            println!("{now}");
            last = now;
        }
        if let Some(line) = alert_line(
            before,
            job.state,
            &keebye_core::task_alerts::spoken_name(job.project.as_deref(), &job.label),
        ) {
            println!("{}", serde_json::json!({ "alert": line }));
        }
        before = job.state;
        match job.state {
            JobState::NeedsYou if !answered && answer.is_some() => {
                answered = true;
                before = JobState::Running;
                block_on(endpoint.respond(&job.id, answer.unwrap(), "edit")).expect("respond");
            }
            state if !state.is_active() || state == JobState::NeedsYou => break,
            _ => {}
        }
    }
}

/// Routing and alert text over made-up jobs: no agent runs.
fn route_offline(speech: &str) {
    let job = |id: &str, label: &str, project: &str, state: JobState, at: &str| JobRef {
        job_id: id.to_string(),
        label: label.to_string(),
        project: Some(project.to_string()),
        state,
        updated_at: Some(at.to_string()),
    };
    let jobs = vec![
        job(
            "j-1",
            "Fix the add function in calc…",
            "calc",
            JobState::NeedsYou,
            "2026-11-25T10:00:00Z",
        ),
        job(
            "j-2",
            "Write release notes",
            "demo-repo",
            JobState::Running,
            "2026-11-25T10:05:00Z",
        ),
    ];
    for j in &jobs {
        println!(
            "{}",
            serde_json::json!({ "job": j.job_id, "label": j.label, "project": j.project, "state": j.state })
        );
    }
    match route(speech, &jobs) {
        Route::Job { job_id, text } => {
            println!(
                "{}",
                serde_json::json!({ "route": "job", "job_id": job_id, "text": text })
            )
        }
        Route::New { text } => println!("{}", serde_json::json!({ "route": "new", "text": text })),
    }
    for state in [
        JobState::Done,
        JobState::NeedsYou,
        JobState::Failed,
        JobState::Cancelled,
    ] {
        println!(
            "{}",
            serde_json::json!({
                "settled": state,
                "alert": alert_line(JobState::Running, state, &keebye_core::task_alerts::spoken_name(jobs[0].project.as_deref(), &jobs[0].label)),
            })
        );
    }
}
