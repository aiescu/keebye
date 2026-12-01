//! Voice tasks against a real local Factory, one route at a time.
//!
//! Talks to whatever Factory the discovery file points at
//! (`$FACTORY_STATE_DIR/integrations/keebye.json`, else
//! `~/.local/share/aiescu-factory/integrations/keebye.json`) through the same
//! client the app uses, so the loopback check, the token handling and the
//! error sentences are the real ones. Prints JSON on stdout; a failure prints
//! `{"error": "..."}` on stderr and exits 1 (2 for a usage error). Never
//! prompts and never prints the token.
//!
//! ```bash
//! cargo run -p keebye --example tasks_probe -- status
//! cargo run -p keebye --example tasks_probe -- projects
//! cargo run -p keebye --example tasks_probe -- compose "fix the stuck pill in keebye"
//! cargo run -p keebye --example tasks_probe -- compose "fix the stuck pill" --cwd "$PWD" --last <project_id>
//! cargo run -p keebye --example tasks_probe -- start <draft_id> [--project <project_id>] [--task "..."]
//! cargo run -p keebye --example tasks_probe -- list
//! cargo run -p keebye --example tasks_probe -- job <job_id>
//! cargo run -p keebye --example tasks_probe -- respond <job_id> "yes, that too"
//! cargo run -p keebye --example tasks_probe -- cancel <job_id>
//! FACTORY_STATE_DIR=/tmp/factory-state cargo run -p keebye --example tasks_probe -- status
//! ```
//!
//! `compose` computes Keebye's project hint the way the app does (the
//! Factory's project list, `--cwd` standing in for the focused terminal's
//! folder, `--last` for the last project used) and prints the compose
//! response with `hint` added. Nothing starts until `start`.

use std::path::PathBuf;
use std::process::ExitCode;

use keebye_lib::factory_tasks::{self, block_on};
use serde_json::{json, Value};

const USAGE: &str =
    "usage: tasks_probe <status | projects | compose <text> [--cwd <dir>] [--last <project_id>] \
| start <draft_id> [--project <project_id>] [--task <text>] | list | job <job_id> \
| respond <job_id> <text> | cancel <job_id>>";

/// Split `args` into positional arguments and `--flag value` pairs.
fn split(args: &[String]) -> Result<(Vec<&str>, Vec<(&str, &str)>), String> {
    let (mut positional, mut flags) = (Vec::new(), Vec::new());
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.strip_prefix("--") {
            Some(flag) => {
                let value = rest.next().ok_or(format!("--{flag} needs a value"))?;
                flags.push((flag, value.as_str()));
            }
            None => positional.push(arg.as_str()),
        }
    }
    Ok((positional, flags))
}

fn to_json<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// Run one command. `Err(None)` is a usage error.
fn run(args: &[String]) -> Result<Value, Option<String>> {
    let (positional, flags) = split(args).map_err(|_| None)?;
    let flag = |name: &str| flags.iter().find(|(f, _)| *f == name).map(|(_, v)| *v);
    let known = |allowed: &[&str]| flags.iter().all(|(f, _)| allowed.contains(f));

    if positional == ["status"] && known(&[]) {
        // A file read only; says why when tasks are not available.
        let status = factory_tasks::status();
        let mut out = to_json(&status)?;
        if !status.available {
            out["reason"] = json!(factory_tasks::discover().err());
        }
        return Ok(out);
    }

    let endpoint = || factory_tasks::discover().map_err(Some);
    let result = match positional.as_slice() {
        ["projects"] if known(&[]) => to_json(block_on(endpoint()?.projects())?),
        ["compose", text] if known(&["cwd", "last"]) => {
            let cwd = flag("cwd").map(PathBuf::from);
            to_json(block_on(factory_tasks::compose_with_hint(
                &endpoint()?,
                text,
                cwd.as_deref(),
                flag("last"),
                "auto",
            ))?)
        }
        ["start", draft_id] if known(&["project", "task"]) => to_json(block_on(
            endpoint()?.start(draft_id, flag("project"), flag("task")),
        )?),
        ["list"] if known(&[]) => to_json(block_on(endpoint()?.jobs())?),
        ["job", job_id] if known(&[]) => to_json(block_on(endpoint()?.job(job_id))?),
        ["respond", job_id, text] if known(&[]) => {
            to_json(block_on(endpoint()?.respond(job_id, text, "edit"))?)
        }
        ["cancel", job_id] if known(&[]) => to_json(block_on(endpoint()?.cancel(job_id))?),
        _ => return Err(None),
    };
    result.map_err(Some)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(out) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&out).unwrap_or_else(|_| out.to_string())
            );
            ExitCode::SUCCESS
        }
        Err(Some(error)) => {
            eprintln!("{}", json!({ "error": error }));
            ExitCode::from(1)
        }
        Err(None) => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
