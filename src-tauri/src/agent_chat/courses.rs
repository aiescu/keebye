//! What the page asks and hears in the usual courses of a chat. The file
//! `tests/fixtures/kee-courses.json` holds it, and the tests of the page play
//! that file, so what they expect is what the app sends.
//!
//! After a change on purpose, run this test with `KEEBYE_WRITE_COURSES=1` to
//! write the file anew, and look at the difference.

use std::path::Path;
use std::sync::Arc;

use keebye_core::account::PRO_PAUSED;
use keebye_core::agent::Access;
use keebye_core::chat::standing::Cut;
use keebye_core::chat::{Item, Works};
use serde::Serialize;
use serde_json::{json, Map, Value};

use super::desk::{Desk, Message};
use super::tests::{until, Stage};
use super::{blocked_by, setup_of, Blocked, Chat, Row, NEED_PRO};
use crate::local_agents::Permit;

const FILE: &str = "../tests/fixtures/kee-courses.json";

const BEGINS: &str = r#"wait
{"type":"system","subtype":"init","session_id":"0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f"}"#;
const READS: &str = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"src/form.html"}}]}}
wait
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"<form>"}]}}
wait"#;

struct Course {
    name: &'static str,
    stage: Arc<Stage>,
    desk: Arc<Desk>,
    id: String,
    /// Why nobody can chat at the moment.
    blocked: Option<Blocked>,
    parts: usize,
}

impl Course {
    /// `prints` is what the program of the agent does in it.
    fn new(name: &'static str, prints: &[&str]) -> Self {
        let stage = Stage::new();
        stage.plays("script");
        std::fs::write(stage.project().join("script"), prints.join("\n")).unwrap();
        let course = Self {
            name,
            desk: stage.desk(),
            stage,
            id: String::new(),
            blocked: None,
            parts: 0,
        };
        let chosen = course.desk.set_own(|own| own.works = Some(Works::Claude));
        chosen.unwrap();
        course.stage.sent.lock().unwrap().clear();
        course.setup();
        course.chats();
        course
    }

    fn write<T: Serialize>(&self, call: &str, with: Value, answer: Result<T, String>) {
        let mut step = json!({ "call": call, "with": with });
        match answer {
            Ok(answer) => step["answer"] = serde_json::to_value(answer).unwrap(),
            Err(error) => step["error"] = error.into(),
        }
        self.stage.sent.lock().unwrap().push(step);
    }

    /// What the page reads instead of an answer to anything that lets Kee work.
    fn refusal(&self) -> Result<(), String> {
        self.blocked.map_or(Ok(()), |why| Err(why.text.into()))
    }

    fn setup(&self) {
        let own = self.desk.own().unwrap_or_default();
        let found = vec![Works::Claude, Works::Codex];
        let setup = setup_of(own, found, self.blocked, None);
        self.write("agent_setup", json!({}), Ok(setup));
    }

    fn chats(&self) {
        self.write("agent_chats", json!({}), self.desk.rows());
    }

    fn send(&mut self, id: Option<&str>, text: &str, access: Access, keep_going: bool) {
        let message = Message {
            id: id.map(Into::into),
            access,
            keep_going,
            ..self.stage.message(text)
        };
        let with = json!({
            "id": id, "text": text, "project": message.project.as_ref().map(|at| &at.id),
            "access": access, "keepGoing": keep_going,
        });
        let sent = self.refusal().and_then(|()| self.desk.send(message));
        if let Ok((row, _)) = &sent {
            self.id = row.id.clone();
        }
        self.write("agent_send", with, sent.map(chat));
    }

    /// The program goes on to its next `wait`, and the page hears of it once.
    fn goes_on(&mut self) {
        let heard = || self.stage.sent.lock().unwrap().len();
        let before = heard();
        self.parts += 1;
        let go = self.stage.project().join(format!("go-{}", self.parts));
        std::fs::write(go, "").unwrap();
        until("heard", || heard() > before);
    }

    fn look(&self, seen: bool) {
        let read = self.desk.chat(&self.id, seen).map(chat);
        self.write("agent_chat", json!({ "id": self.id, "seen": seen }), read);
    }

    fn options(&self, access: Access, keep_going: bool) {
        let with = json!({ "id": self.id, "access": access, "keepGoing": keep_going });
        let more = self.refusal();
        let set = self.desk.options(&self.id, access, keep_going, more);
        self.write("agent_options", with, set);
    }

    fn stop(&self) {
        let stopped = self.desk.stop(&self.id);
        self.write("agent_stop", json!({ "id": self.id }), stopped);
    }

    /// The same on every computer.
    fn done(self) -> (String, Value) {
        let id = format!("c-course-{}", self.name);
        let folder = self.stage.project().to_string_lossy().into_owned();
        let known = [(&*self.id, &*id), (&*folder, "/Users/ana/site")];
        let mut steps = self.stage.sent.lock().unwrap().clone();
        steps.iter_mut().for_each(|step| replace(step, &known));
        (self.name.into(), steps.into())
    }
}

fn chat((row, items): (Row, Vec<Item>)) -> Chat {
    Chat { row, items }
}

fn replace(value: &mut Value, known: &[(&str, &str)]) {
    match value {
        Value::String(text) => {
            if let Some((_, by)) = known.iter().find(|(own, _)| own == text) {
                *text = (*by).to_owned();
            }
        }
        Value::Array(all) => all.iter_mut().for_each(|one| replace(one, known)),
        Value::Object(all) => all.values_mut().for_each(|one| replace(one, known)),
        _ => {}
    }
}

fn answer() -> (String, Value) {
    let says = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"The form "}}}
wait
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"asks for a name."}}}
wait
{"type":"assistant","message":{"content":[{"type":"text","text":"The form asks for a name."}]}}
{"type":"result","subtype":"success","is_error":false,"result":"The form asks for a name."}
wait"#;
    let mut course = Course::new("answer", &[BEGINS, READS, says]);
    course.send(None, "What does the form ask for?", Access::Read, false);
    for _ in 0..6 {
        course.goes_on();
    }
    course.look(false);
    course.chats();
    course.look(true);
    course.done()
}

fn question() -> (String, Value) {
    let asks = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"There are two forms. Which one do you mean?"}]}}
{"type":"result","subtype":"success","is_error":false,"result":"There are two forms. Which one do you mean?"}
wait"#;
    let mut course = Course::new("question", &[BEGINS, asks]);
    course.send(None, "Fix the label of the form", Access::Edit, false);
    course.goes_on();
    course.goes_on();
    course.chats();
    course.look(true);
    course.chats();
    course.done()
}

/// The person lets it wait, and then not.
fn limit() -> (String, Value) {
    let ends = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"rejected","resetsAt":1900000000}}
{"type":"result","subtype":"success","is_error":true,"result":"You've hit your session limit"}"#;
    let mut course = Course::new("limit", &[BEGINS, ends]);
    course.send(None, "Read all of it", Access::Read, false);
    course.goes_on();
    course.look(true);
    course.options(Access::Read, true);
    course.look(true);
    course.options(Access::Read, false);
    course.look(true);
    course.done()
}

fn too_old() -> (String, Value) {
    let ends = "wait\nfails: error: unknown option '--restricted'";
    let mut course = Course::new("tooOld", &[ends]);
    course.send(None, "Hello", Access::Read, false);
    course.goes_on();
    course.look(true);
    course.done()
}

fn signed_out_of_the_agent() -> (String, Value) {
    let ends = r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"Not logged in · Please run /login"}]},"error":"authentication_failed"}
{"type":"result","subtype":"success","is_error":true,"result":"Not logged in · Please run /login"}"#;
    let mut course = Course::new("signedOutOfAgent", &[BEGINS, ends]);
    course.send(None, "Hello", Access::Read, false);
    course.goes_on();
    course.look(true);
    course.done()
}

/// Pro ends while a chat works. It can still be read, held back and stopped.
fn without_pro() -> (String, Value) {
    let mut course = Course::new("withoutPro", &[BEGINS, READS]);
    course.send(None, "What does the form ask for?", Access::Edit, true);
    course.goes_on();
    course.stage.may(Permit::Closed(NEED_PRO));
    course.blocked = blocked_by(true, false, false, NEED_PRO);
    course.setup();
    course.chats();
    course.look(true);
    course.send(None, "And the button?", Access::Read, false);
    course.options(Access::Read, false);
    course.options(Access::Edit, false);
    course.stop();
    // It has to be checked again.
    course.blocked = blocked_by(true, false, false, PRO_PAUSED);
    course.setup();
    course.done()
}

/// The person signs out of Keebye while a chat works, and in again.
fn signed_out() -> (String, Value) {
    let mut course = Course::new("signedOut", &[BEGINS, READS]);
    course.send(None, "What does the form ask for?", Access::Read, false);
    course.goes_on();
    let who = course.stage.who.lock().unwrap().take();
    course.desk.leave(Cut::SignedOut);
    course.desk.tell_all();
    course.blocked = blocked_by(false, false, false, NEED_PRO);
    course.setup();
    course.chats();
    course.look(true);
    course.stage.signs_in(who);
    course.blocked = None;
    course.setup();
    course.chats();
    course.look(true);
    course.done()
}

#[test]
fn the_page_is_tested_with_what_the_app_sends() {
    let courses: Map<_, _> = [
        answer(),
        question(),
        limit(),
        too_old(),
        signed_out_of_the_agent(),
        without_pro(),
        signed_out(),
    ]
    .into_iter()
    .collect();
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(FILE);
    if std::env::var_os("KEEBYE_WRITE_COURSES").is_some() {
        let text = serde_json::to_string_pretty(&courses).unwrap() + "\n";
        std::fs::write(&file, text).unwrap();
    }
    let kept = std::fs::read_to_string(&file).unwrap();
    let kept: Map<String, Value> = serde_json::from_str(&kept).unwrap();
    for (name, now) in &courses {
        let kept = kept.get(name).and_then(Value::as_array);
        for (at, step) in now.as_array().into_iter().flatten().enumerate() {
            let kept = kept.and_then(|kept| kept.get(at));
            assert_eq!(kept, Some(step), "step {at} of {name} in {FILE}");
        }
    }
    assert_eq!(kept, courses);
}
