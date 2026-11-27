//! shellf: the Windows app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logic;

#[cfg(windows)]
fn main() {}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "{} is a Windows application. Build it with --target x86_64-pc-windows-msvc.",
        shellf_core::APP_NAME
    );
    std::process::exit(1);
}
