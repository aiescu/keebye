//! What Keebye reads from a terminal, and what it would do to a transcript.
//!
//! ```bash
//! # the frontmost app, after a delay to switch to it
//! cargo run -p keebye --example terminal_probe -- --after 3
//! # a terminal app by process id, wherever it is
//! cargo run -p keebye --example terminal_probe -- --pid "$(pgrep -x Terminal)"
//! # and shape a transcript the way a dictation would be
//! cargo run -p keebye --example terminal_probe -- --pid 123 "open appstate.rs"
//! # or with the terminal's state given instead of read
//! cargo run -p keebye --example terminal_probe -- --cwd "$PWD" --process zsh "git add appstate.rs"
//! ```

#[cfg(target_os = "macos")]
fn main() {
    use keebye_core::devtext::{self, Context};
    use keebye_lib::terminal;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
    };
    let text = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && (*i == 0 || !args[i - 1].starts_with("--")))
        .map(|(_, a)| a.as_str())
        .last();

    let started = std::time::Instant::now();
    let given = value("--cwd")
        .zip(value("--process"))
        .map(|(cwd, process)| terminal::Foreground {
            process: process.clone(),
            cwd: cwd.into(),
        });
    let ctx = match value("--pid").and_then(|p| p.parse::<i32>().ok()) {
        _ if given.is_some() => given.map(|fg| Context {
            target: devtext::target_for(&fg.process),
            files: terminal::list_files(&fg.cwd),
        }),
        Some(pid) => terminal::foreground_of(pid).map(|fg| {
            println!("process: {}\ncwd:     {}", fg.process, fg.cwd.display());
            let target = devtext::target_for(&fg.process);
            Context {
                target,
                files: terminal::list_files(&fg.cwd),
            }
        }),
        None => {
            if let Some(secs) = value("--after").and_then(|s| s.parse::<u64>().ok()) {
                std::thread::sleep(std::time::Duration::from_secs(secs));
            }
            terminal::context()
        }
    };
    let took = started.elapsed();

    match ctx {
        None => println!("not a terminal Keebye can read"),
        Some(ctx) => {
            println!(
                "target:  {:?}\nfiles:   {}\nread in: {} ms",
                ctx.target,
                ctx.files.len(),
                took.as_millis()
            );
            if let Some(text) = text {
                let (out, prose) = devtext::apply(text, &ctx);
                println!("\nheard:   {text}\ntyped:   {out}\npolish:  {prose}");
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("terminal_probe is macOS-only");
}
