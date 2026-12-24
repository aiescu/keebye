//! The chats with Kee, the agent of Keebye. It works through the Claude Code or
//! Codex that the person has installed, with their account, one program for one
//! message.
#![allow(dead_code)]

mod command;
mod desk;
mod work;

#[cfg(test)]
mod tests;

/// A time in Unix seconds, as the page reads it.
fn iso(unix: i64) -> String {
    crate::local_agents::iso8601_at(unix)
}
