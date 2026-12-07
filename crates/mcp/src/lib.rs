//! `shellf-mcp`: AI access. Lets the user's local Claude Code run commands the user defined
//! in advance, on machines the user picked.
//!
//! - [`template`]: command templates with typed placeholders, filled with safely quoted values.
//! - [`protocol`]: the JSON lines spoken over the named pipe between bridge and app.
//! - [`server`]: the app side of the pipe (token check, then requests to a [`server::Handler`]).
//! - [`bridge`]: the MCP server that Claude Code starts (`shellf.exe mcp`), which forwards
//!   tool calls to the app.
//! - [`stdio`]: [`run_stdio`], the entry point of `shellf.exe mcp`.
//!
//! Commands, parameter values, outputs, tokens and machine names never reach a log line.

pub mod bridge;
pub mod protocol;
pub mod server;
pub mod stdio;
pub mod template;

pub use bridge::{Backend, NOT_RUNNING, StreamBackend, run};
pub use protocol::{
    CommandInfo, MAX_LINE, MachineInfo, ParamInfo, PipeRequest, PipeResponse, encode_line,
    pipe_name, read_message,
};
pub use server::{Handler, serve_connection};
#[cfg(windows)]
pub use server::{PipeServer, listen};
pub use stdio::run_stdio;
pub use template::{Param, ParamKind, TemplateError, parse, quote, render, wrap_for_exec};
