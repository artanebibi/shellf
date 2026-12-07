//! MCP mode: what `shellf.exe mcp` runs when Claude Code starts it. Speaks MCP on stdin and
//! stdout and forwards tool calls to the running shellf app over the named pipe, using the
//! token from `SHELLF_MCP_TOKEN`.
//!
//! Only JSON-RPC goes to stdout; nothing is logged.

use zeroize::Zeroizing;

use crate::bridge::{StreamBackend, run};

const NO_TOKEN: &str = "SHELLF_MCP_TOKEN is not set, so shellf cannot be reached. In shellf open Settings → AI access, copy the setup command (it adds this server with --env SHELLF_MCP_TOKEN=...) and run it again, then restart Claude Code.";

#[cfg(windows)]
type Pipe = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(not(windows))]
type Pipe = tokio::io::DuplexStream;

#[cfg(windows)]
async fn open_pipe() -> Result<Pipe, String> {
    use tokio::net::windows::named_pipe::ClientOptions;
    /// Windows' ERROR_PIPE_BUSY: every instance is in use for a moment.
    const ERROR_PIPE_BUSY: i32 = 231;
    let name = crate::protocol::pipe_name();
    for _ in 0..20 {
        match ClientOptions::new().open(&name) {
            Ok(client) => return Ok(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(_) => break,
        }
    }
    Err(crate::bridge::NOT_RUNNING.to_string())
}

#[cfg(not(windows))]
async fn open_pipe() -> Result<Pipe, String> {
    Err("shellf's MCP mode runs on Windows only".to_string())
}

async fn connect(token: Option<Zeroizing<String>>) -> Result<StreamBackend<Pipe>, String> {
    let Some(token) = token else {
        return Err(NO_TOKEN.to_string());
    };
    let pipe = open_pipe().await?;
    StreamBackend::connect(pipe, &token).await
}

/// Runs MCP mode on stdin and stdout until Claude Code closes stdin. Returns the process
/// exit code: 0 normally, 1 if the async runtime cannot start.
pub fn run_stdio() -> i32 {
    let token = std::env::var("SHELLF_MCP_TOKEN")
        .ok()
        .map(|t| Zeroizing::new(t.trim().to_string()))
        .filter(|t| !t.is_empty());
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        eprintln!("shellf: could not start MCP mode");
        return 1;
    };
    runtime.block_on(run(tokio::io::stdin(), tokio::io::stdout(), move || {
        connect(token.clone())
    }));
    0
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn connect_explains_what_is_missing() {
        let err = connect(None).await.unwrap_err();
        assert!(err.starts_with("SHELLF_MCP_TOKEN is not set"));
        let err = connect(Some(Zeroizing::new("t".into()))).await.unwrap_err();
        assert_eq!(err, "shellf's MCP mode runs on Windows only");
    }
}
