// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `keebye mcp` is the stdio bridge agents launch (see `mcp_stdio`). It must
    // be picked before Tauri starts: the single-instance guard would otherwise
    // make this second process exit, and nothing but protocol messages may
    // reach stdout in that mode.
    if let Some(code) = keebye_lib::mcp_stdio::run_if_requested(std::env::args_os()) {
        std::process::exit(code);
    }
    keebye_lib::run()
}
