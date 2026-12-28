//! Compiled on demand by runner_tests.rs. Only accepts a disposable test
//! checkout. Reads an instruction from stdin and emits synthetic JSONL.
use std::io::{Read, Write};
use std::{env, fs, io, process, thread, time::Duration};

/// End this turn at the account's usage limit, when the case says so.
fn limit(case: &str, visits: usize, claude: bool) {
    let limited = match case {
        "once" | "words" | "edit" => visits == 1,
        // Twice, with one finished step before each.
        "worked" => visits <= 4,
        "review" => visits == 2,
        "warning" => false,
        _ => true,
    };
    if claude {
        // What a tool prints is no limit, whatever it says.
        println!(
            r#"{{"type":"user","message":{{"content":[{{"type":"{}","is_error":true,"content":"You've hit your limit · resets in 9h"}}]}}}}"#,
            if case == "worked" {
                "tool_result"
            } else {
                "text"
            }
        );
    } else if case == "worked" {
        println!(
            r#"{{"type":"item.completed","item":{{"type":"command_execution","command":"ls","status":"completed","exit_code":0,"aggregated_output":"You've hit your usage limit."}}}}"#
        );
    }
    if case == "warning" && claude {
        println!(
            r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"allowed_warning","resetsAt":1900000000}}}}"#
        );
    }
    if case == "warning" || case == "words" {
        // Ends without a result, after the agent wrote about a limit.
        let words = "You've hit your usage limit. Try again in 9h.";
        if claude {
            println!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{words}"}}]}}}}"#
            );
        } else {
            println!(
                r#"{{"type":"item.completed","item":{{"type":"agent_message","text":"{words}"}}}}"#
            );
        }
        process::exit(1);
    }
    if !limited {
        return;
    }
    if case == "edit" {
        println!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"Edit","input":{{"file_path":"../outside"}}}}]}}}}"#
        );
    }
    if case == "stderr" {
        eprintln!("starting\nERROR: You've hit your usage limit. Try again in 2h.");
        process::exit(1);
    }
    let text = match case {
        "no-time" => "You've hit your limit",
        "pay" => "You've hit your monthly spend limit",
        "model" => "You've hit your Opus limit",
        _ => "You've hit your limit · resets in 9h",
    };
    if claude {
        // The event has the exact time, the text only a rough one.
        if !matches!(case, "no-time" | "pay" | "model") {
            println!(
                r#"{{"type":"rate_limit_event","rate_limit_info":{{"status":"rejected","resetsAt":1900000000}}}}"#
            );
        }
        println!(r#"{{"type":"result","subtype":"success","is_error":true,"result":"{text}"}}"#);
    } else {
        let message = if matches!(case, "no-time" | "pay" | "model") {
            text.to_owned()
        } else {
            r#"{\"error\":{\"type\":\"usage_limit_reached\",\"message\":\"The usage limit has been reached\",\"resets_at\":1900000000}}"#.to_owned()
        };
        println!(r#"{{"type":"turn.failed","error":{{"message":"{message}"}}}}"#);
    }
    process::exit(1);
}

/// Prints what a test wrote down, line by line. At its first "wait" it waits for
/// the file "go-1", and so on, so that the test can see what each part leads to.
fn play(script: &str) {
    let mut waits = 0;
    for line in script.lines() {
        if line == "wait" {
            waits += 1;
            for _ in 0..10_000 {
                if fs::metadata(format!("go-{waits}")).is_ok() {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
        } else if let Some(said) = line.strip_prefix("fails: ") {
            eprintln!("{said}");
            process::exit(1);
        } else {
            println!("{line}");
        }
    }
}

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
    fs::write(format!("{turn}-stdin"), &input).unwrap();
    let mut visits = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open("visits")
        .unwrap();
    writeln!(visits, "{turn}").unwrap();
    let visits = fs::read_to_string("visits").unwrap().lines().count();
    fs::write(format!("input-{visits}"), input).unwrap();
    if scenario == "script" {
        return play(&fs::read_to_string("script").unwrap());
    }
    if scenario == "blocked" || resume && scenario == "blocked-review" {
        thread::sleep(Duration::from_secs(30));
        process::exit(2);
    }
    if scenario == "lost" && resume {
        eprintln!("No conversation found with session ID: 019fe8f3");
        process::exit(1);
    }
    if scenario == "failure" || resume && scenario == "review-failure" {
        eprintln!("Authentication required for example-private-address");
        process::exit(1);
    }
    let id = if resume && scenario == "switched" {
        "019fe8f3-e859-7f6d-90fd-b72a079d5051"
    } else if scenario == "invalid" {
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
    if let Some(case) = scenario.strip_prefix("limit-") {
        limit(case, visits, claude);
    }
    if scenario == "pieces" {
        println!(
            r#"{{"type":"stream_event","event":{{"type":"content_block_start","content_block":{{"type":"text"}}}}}}"#
        );
        for piece in ["Finished ", "the ", "request."] {
            println!(
                r#"{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"{piece}"}}}}}}"#
            );
            thread::sleep(Duration::from_millis(250));
        }
    }
    if scenario == "outside" || resume && scenario == "review-outside" {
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
    let long: String = (1..=60)
        .map(|n| format!(r"{n}. Field {n} of the form accepts an empty name. Check it before the form is saved.\n"))
        .chain([if scenario == "long-question" {
            "Which of these should I fix first?".into()
        } else {
            "That is all I found.".into()
        }])
        .collect();
    let mut text = if scenario.starts_with("long-") {
        &long
    } else if !resume && scenario == "question" || resume && scenario == "review-question" {
        "Which label should I use?"
    } else if !resume && scenario == "decision" {
        "Please confirm the new label before I continue."
    } else {
        "Finished the request."
    };
    if claude {
        println!(r#"{{"type":"result","subtype":"success","result":"{text}","is_error":false}}"#);
    } else {
        if resume && scenario.starts_with("repair-") {
            if scenario == "repair-failure" && visits >= 3 {
                process::exit(1);
            }
            let pass = match scenario.as_str() {
                "repair-once" => visits >= 3,
                "repair-twice" => visits >= 4,
                _ => false,
            };
            let (code, log) = if pass {
                text = r#"Checked the changes.\nKEEBYE_CHECKS_PASSED"#;
                (0, "test result: ok. 1 passed; 0 failed")
            } else {
                text = match scenario.as_str() {
                    "repair-ask" => r#"Which setting should I use?\nKEEBYE_CHECKS_REPAIRABLE"#,
                    "repair-ask-bold" => {
                        r#"Please **confirm** before I edit the project.\nKEEBYE_CHECKS_REPAIRABLE"#
                    }
                    "repair-ask-break" => {
                        r#"Please\nconfirm before I continue.\nKEEBYE_CHECKS_REPAIRABLE"#
                    }
                    "repair-ask-approval" => {
                        r#"I need **your approval** to change this file.\nKEEBYE_CHECKS_REPAIRABLE"#
                    }
                    "repair-unconfirmed" => "Tests still fail.",
                    "repair-conflicting" => {
                        r#"Tests failed.\nKEEBYE_CHECKS_PASSED\nKEEBYE_CHECKS_REPAIRABLE"#
                    }
                    _ => {
                        r#"The shade assertion still fails. I can correct the label locally.\nKEEBYE_CHECKS_REPAIRABLE"#
                    }
                };
                (1, "test result: FAILED. 0 passed; 1 failed")
            };
            println!(
                r#"{{"type":"item.completed","item":{{"type":"command_execution","command":"cargo test","status":"completed","exit_code":{code},"aggregated_output":"{log}"}}}}"#
            );
        }
        if resume
            && matches!(
                scenario.as_str(),
                "review" | "late-edit" | "no-report" | "failed-check"
            )
        {
            let (code, log) = if scenario == "failed-check" {
                (1, "1 failed")
            } else {
                (0, "1 passed")
            };
            println!(
                r#"{{"type":"item.completed","item":{{"type":"command_execution","command":"cargo test","status":"completed","exit_code":{code},"aggregated_output":"{log}"}}}}"#
            );
            if scenario == "late-edit" {
                println!(
                    r#"{{"type":"item.completed","item":{{"type":"file_change","changes":[{{"path":"src/lib.rs","kind":"add"}}]}}}}"#
                );
            }
        }
        if resume
            && matches!(
                scenario.as_str(),
                "review" | "late-edit" | "no-check" | "failed-check"
            )
        {
            text = r#"Checked the changes.\nKEEBYE_CHECKS_PASSED"#;
        }
        println!(
            r#"{{"type":"item.completed","item":{{"type":"agent_message","text":"{text}"}}}}"#
        );
        println!(r#"{{"type":"turn.completed"}}"#);
    }
    if scenario == "nonzero" {
        process::exit(5);
    }
}
