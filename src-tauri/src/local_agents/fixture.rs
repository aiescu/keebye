//! Compiled on demand by runner_tests.rs. Only accepts a disposable test
//! checkout. Reads an instruction from stdin and emits synthetic JSONL.
use std::io::{Read, Write};
use std::{env, fs, io, process, thread, time::Duration};

fn main() {
    let dir = env::current_dir().unwrap();
    assert!(dir.ends_with("reviewed repo"));
    assert!(dir
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("keebye-run-"));
    let scenario = fs::read_to_string("scenario").unwrap();
    let args: Vec<_> = env::args().skip(1).collect();
    let claude = args.iter().any(|a| a == "-p");
    let resume = args.iter().any(|a| a == "resume" || a == "--resume");
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let turn = if resume { "resume" } else { "start" };
    fs::write(format!("{turn}-args"), args.join("\n")).unwrap();
    fs::write(format!("{turn}-stdin"), input).unwrap();
    let mut visits = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open("visits")
        .unwrap();
    writeln!(visits, "{turn}").unwrap();
    if scenario == "blocked" {
        thread::sleep(Duration::from_secs(30));
        process::exit(2);
    }
    if scenario == "failure" {
        eprintln!("Authentication required for example-private-address");
        process::exit(1);
    }
    let id = if scenario == "invalid" {
        "last-user-session"
    } else {
        "019fe8f3-e859-7f6d-90fd-b72a079d5050"
    };
    if claude {
        println!(r#"{{"type":"system","subtype":"init","session_id":"{id}"}}"#);
    } else {
        println!(r#"{{"type":"thread.started","thread_id":"{id}"}}"#);
    }
    if scenario == "empty" {
        return;
    }
    if scenario == "outside" {
        if claude {
            println!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"Edit","input":{{"file_path":"../outside"}}}}]}}}}"#
            );
        } else {
            println!(
                r#"{{"type":"item.completed","item":{{"type":"file_change","changes":[{{"path":"../outside","kind":"add"}}]}}}}"#
            );
        }
    }
    let text = if !resume && scenario == "question" {
        "Which label should I use?"
    } else {
        "Finished the request."
    };
    if claude {
        println!(r#"{{"type":"result","subtype":"success","result":"{text}","is_error":false}}"#);
    } else {
        println!(
            r#"{{"type":"item.completed","item":{{"type":"agent_message","text":"{text}"}}}}"#
        );
        println!(r#"{{"type":"turn.completed"}}"#);
    }
    if scenario == "nonzero" {
        process::exit(5);
    }
}
