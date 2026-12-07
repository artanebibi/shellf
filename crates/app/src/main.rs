//! shellf: the Windows app. All real code is Windows-only (decision 004); elsewhere the
//! binary prints a notice, and only the pure helpers in `logic` build, for their tests.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logic;

#[cfg(windows)]
mod actions;
#[cfg(windows)]
mod ai_access;
#[cfg(windows)]
mod app;
#[cfg(windows)]
mod appearance;
#[cfg(windows)]
mod completion;
#[cfg(windows)]
mod device;
#[cfg(windows)]
mod files;
#[cfg(windows)]
mod highlighting;
#[cfg(windows)]
mod logger;
#[cfg(windows)]
mod macros;
#[cfg(windows)]
mod monitoring;
#[cfg(windows)]
mod services;
#[cfg(windows)]
mod sessions;
#[cfg(windows)]
mod status;
#[cfg(windows)]
mod ui;

#[cfg(windows)]
fn main() {
    // `shellf.exe mcp`: the MCP server Claude Code starts (decision 195). No window: it
    // passes the AI's requests to the running shellf over a pipe and exits with stdin.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        std::process::exit(shellf_mcp::run_stdio());
    }
    app::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "{} is a Windows application. Build it with --target x86_64-pc-windows-msvc.",
        shellf_core::APP_NAME
    );
    std::process::exit(1);
}
