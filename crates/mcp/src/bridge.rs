//! The MCP side: `shellf.exe mcp` speaks MCP (JSON-RPC 2.0, one JSON object per line) to
//! Claude Code on stdin and stdout, and forwards tool calls to the shellf app through a
//! [`Backend`].

use std::collections::BTreeMap;
use std::future::Future;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, ReadHalf, WriteHalf};
use zeroize::{Zeroize, Zeroizing};

use crate::protocol::{
    LineRead, MAX_LINE, PipeRequest, PipeResponse, encode_line, read_line_limited, read_message,
};

/// The tool result when shellf cannot be reached.
pub const NOT_RUNNING: &str = "shellf is not running, is locked, or AI access is off. Open shellf, unlock it and switch on Settings → AI access.";

const LOST: &str = "The connection to shellf was lost, so this may not have run. Try again; if it keeps failing, check that shellf is open and unlocked and that Settings → AI access is on.";

/// MCP versions this bridge understands, newest first.
const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// The version used when the client asks for one we do not know.
const DEFAULT_VERSION: &str = "2025-06-18";

const INSTRUCTIONS: &str = "These tools reach the user's own machines through the shellf SSH client, only machines the user picked. Call list_machines and list_commands first. Prefer run_command: it runs a command the user allowed in advance, at once; fill each {placeholder} of its template through `params` (shellf checks and quotes every value). When no allowed command fits, run_other_command proposes any command line; the user sees it in shellf and must approve it, so it can take a while or be refused.";

/// Something that answers pipe requests: the app through the named pipe, or a fake in tests.
pub trait Backend: Send {
    fn call(&mut self, request: PipeRequest) -> BoxFuture<'_, Result<PipeResponse, String>>;
}

/// A [`Backend`] over any stream: sends Hello with the token first, expects Ready, then
/// one request and one response per line.
pub struct StreamBackend<S> {
    reader: BufReader<ReadHalf<S>>,
    writer: WriteHalf<S>,
}

impl<S> std::fmt::Debug for StreamBackend<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StreamBackend")
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> StreamBackend<S> {
    /// Says hello with `token` and waits for Ready.
    pub async fn connect(stream: S, token: &str) -> Result<Self, String> {
        let (read, writer) = tokio::io::split(stream);
        let mut backend = StreamBackend {
            reader: BufReader::new(read),
            writer,
        };
        let mut hello = PipeRequest::Hello {
            token: token.to_string(),
        };
        let line = Zeroizing::new(encode_line(&hello));
        if let PipeRequest::Hello { token } = &mut hello {
            token.zeroize();
        }
        match backend.exchange(&line).await {
            Ok(PipeResponse::Ready) => Ok(backend),
            Ok(PipeResponse::Error { message }) if message == "wrong token" => Err(
                "shellf did not accept the token. In shellf open Settings → AI access, copy the setup command again and run it."
                    .to_string(),
            ),
            Ok(PipeResponse::Error { message }) => Err(message),
            Ok(_) => Err("shellf gave an unexpected answer.".to_string()),
            Err(_) => Err(NOT_RUNNING.to_string()),
        }
    }

    async fn exchange(&mut self, line: &[u8]) -> Result<PipeResponse, ()> {
        self.writer.write_all(line).await.map_err(drop)?;
        self.writer.flush().await.map_err(drop)?;
        match read_message(&mut self.reader).await {
            Ok(Some(response)) => Ok(response),
            _ => Err(()),
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin + Send> Backend for StreamBackend<S> {
    fn call(&mut self, request: PipeRequest) -> BoxFuture<'_, Result<PipeResponse, String>> {
        async move {
            let line = Zeroizing::new(encode_line(&request));
            self.exchange(&line).await.map_err(|()| LOST.to_string())
        }
        .boxed()
    }
}

/// Runs the MCP server on `input` and `output` until input ends. `connect` makes a fresh
/// backend whenever one is needed (the first tool call, or after the last one failed), so
/// shellf may be started after Claude Code.
pub async fn run<I, O, F, Fut, B>(input: I, mut output: O, mut connect: F)
where
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<B, String>>,
    B: Backend,
{
    let mut reader = BufReader::new(input);
    let mut backend: Option<B> = None;
    let mut buf = Zeroizing::new(Vec::new());
    loop {
        let reply = match read_line_limited(&mut reader, &mut buf, MAX_LINE).await {
            Ok(LineRead::Eof) | Err(_) => break,
            Ok(LineRead::TooLong) => Some(rpc_error(Value::Null, -32700, "Parse error")),
            Ok(LineRead::Line) => {
                if buf.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                match serde_json::from_slice::<Value>(&buf) {
                    Ok(message) => handle(message, &mut backend, &mut connect).await,
                    Err(_) => Some(rpc_error(Value::Null, -32700, "Parse error")),
                }
            }
        };
        if let Some(reply) = reply {
            let line = Zeroizing::new(encode_line(&reply));
            if output.write_all(&line).await.is_err() || output.flush().await.is_err() {
                break;
            }
        }
    }
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// Answers one JSON-RPC message; `None` for notifications and stray responses.
async fn handle<F, Fut, B>(
    message: Value,
    backend: &mut Option<B>,
    connect: &mut F,
) -> Option<Value>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<B, String>>,
    B: Backend,
{
    let Value::Object(mut message) = message else {
        return Some(rpc_error(Value::Null, -32600, "Invalid Request"));
    };
    let id = message.remove("id");
    let Some(Value::String(method)) = message.remove("method") else {
        // A response from the client gets no reply; a broken request does.
        if message.contains_key("result") || message.contains_key("error") {
            return None;
        }
        return id.map(|id| rpc_error(id, -32600, "Invalid Request"));
    };
    // Notifications get no reply, whatever they are.
    let id = id?;
    let params = message.remove("params").unwrap_or(Value::Null);
    let reply = match method.as_str() {
        "initialize" => rpc_result(id, initialize(&params)),
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({ "tools": tools() })),
        "tools/call" => {
            let Value::Object(params) = params else {
                return Some(rpc_error(id, -32602, "Invalid params"));
            };
            let Some(Value::String(name)) = params.get("name") else {
                return Some(rpc_error(id, -32602, "Invalid params: name is missing"));
            };
            let arguments = match params.get("arguments") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(args)) => args.clone(),
                Some(_) => return Some(rpc_error(id, -32602, "Invalid params: arguments")),
            };
            let (text, is_error) = call_tool(name, arguments, backend, connect).await;
            rpc_result(
                id,
                json!({ "content": [{ "type": "text", "text": text }], "isError": is_error }),
            )
        }
        _ => rpc_error(id, -32601, "Method not found"),
    };
    Some(reply)
}

fn initialize(params: &Value) -> Value {
    let asked = params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|v| VERSIONS.contains(v))
        .unwrap_or(DEFAULT_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "shellf", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn tools() -> Value {
    let no_input = json!({ "type": "object", "properties": {}, "additionalProperties": false });
    json!([
        {
            "name": "list_machines",
            "title": "List machines",
            "description": "Lists the machines the user picked for AI access in shellf: id, name and folder. Use an id from here as `machine` in run_command.",
            "inputSchema": no_input,
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "list_commands",
            "title": "List commands",
            "description": "Lists the commands the user allowed: id, name, description, the command template and its parameters with what each accepts. Use an id from here as `command` in run_command.",
            "inputSchema": no_input,
            "annotations": { "readOnlyHint": true, "openWorldHint": false },
        },
        {
            "name": "run_command",
            "title": "Run an allowed command",
            "description": "Runs one allowed command on one picked machine over SSH and returns its output (stdout and stderr together) and exit status. Only commands from list_commands on machines from list_machines can run. Parameter values must follow each parameter's rule and are passed as single quoted words. The user may have to approve the run in shellf first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "machine": { "type": "string", "description": "A machine id from list_machines." },
                    "command": { "type": "string", "description": "A command id from list_commands." },
                    "params": {
                        "type": "object",
                        "description": "The command's parameters by name, all as strings. Leave out for commands without parameters.",
                        "additionalProperties": { "type": "string" },
                    },
                },
                "required": ["machine", "command"],
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": false },
        },
        {
            "name": "run_other_command",
            "title": "Propose another command",
            "description": "Proposes a shell command line that is not in the allowed list, on one picked machine. The user sees the exact command line in shellf and allows or denies it; if allowed it runs over SSH (through sh) and returns its output (stdout and stderr together) and exit status. Use it only when no command from list_commands fits.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "machine": { "type": "string", "description": "A machine id from list_machines." },
                    "command_line": { "type": "string", "description": "The full shell command line to run." },
                },
                "required": ["machine", "command_line"],
                "additionalProperties": false,
            },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": false },
        },
    ])
}

/// Runs one tool; returns the result text and whether it is an error.
async fn call_tool<F, Fut, B>(
    name: &str,
    arguments: Map<String, Value>,
    backend: &mut Option<B>,
    connect: &mut F,
) -> (String, bool)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<B, String>>,
    B: Backend,
{
    let request = match name {
        "list_machines" => PipeRequest::ListMachines,
        "list_commands" => PipeRequest::ListCommands,
        "run_command" => match run_request(arguments) {
            Ok(request) => request,
            Err(text) => return (text.to_string(), true),
        },
        "run_other_command" => match other_request(arguments) {
            Ok(request) => request,
            Err(text) => return (text.to_string(), true),
        },
        _ => {
            return (
                "Unknown tool. The tools are list_machines, list_commands, run_command and run_other_command."
                    .to_string(),
                true,
            );
        }
    };
    let response = match forward(request, backend, connect).await {
        Ok(response) => response,
        Err(text) => return (text, true),
    };
    match response {
        PipeResponse::Machines { machines } => (pretty(&machines), false),
        PipeResponse::Commands { commands } => (pretty(&commands), false),
        PipeResponse::Output { text, .. } => (text, false),
        PipeResponse::Error { message } => (message, true),
        PipeResponse::Ready => ("shellf gave an unexpected answer.".to_string(), true),
    }
}

fn pretty<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

fn run_request(arguments: Map<String, Value>) -> Result<PipeRequest, &'static str> {
    const USAGE: &str = "run_command needs `machine` (an id from list_machines), `command` (an id from list_commands) and, if the command has parameters, `params`: an object of string values.";
    let mut machine = None;
    let mut command = None;
    let mut params = BTreeMap::new();
    for (key, value) in arguments {
        match (key.as_str(), value) {
            ("machine", Value::String(v)) => machine = Some(v),
            ("command", Value::String(v)) => command = Some(v),
            ("params", Value::Null) => {}
            ("params", Value::Object(map)) => {
                for (name, value) in map {
                    let value = match value {
                        Value::String(s) => s,
                        Value::Number(n) => n.to_string(),
                        _ => return Err(USAGE),
                    };
                    params.insert(name, value);
                }
            }
            _ => return Err(USAGE),
        }
    }
    match (machine, command) {
        (Some(machine), Some(command)) => Ok(PipeRequest::Run {
            machine,
            command,
            params,
        }),
        _ => Err(USAGE),
    }
}

fn other_request(arguments: Map<String, Value>) -> Result<PipeRequest, &'static str> {
    const USAGE: &str = "run_other_command needs `machine` (an id from list_machines) and `command_line` (the command to run, not empty).";
    let mut machine = None;
    let mut command_line = None;
    for (key, value) in arguments {
        match (key.as_str(), value) {
            ("machine", Value::String(v)) => machine = Some(v),
            ("command_line", Value::String(v)) if !v.trim().is_empty() => command_line = Some(v),
            _ => return Err(USAGE),
        }
    }
    match (machine, command_line) {
        (Some(machine), Some(command_line)) => Ok(PipeRequest::RunOther {
            machine,
            command_line,
        }),
        _ => Err(USAGE),
    }
}

/// Sends a request, connecting first if needed. A failed call drops the backend so the
/// next one reconnects.
async fn forward<F, Fut, B>(
    request: PipeRequest,
    backend: &mut Option<B>,
    connect: &mut F,
) -> Result<PipeResponse, String>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<B, String>>,
    B: Backend,
{
    // A list request is safe to repeat, so a stale connection (shellf restarted since the
    // last call) gets one fresh try.
    let repeatable = !matches!(
        request,
        PipeRequest::Run { .. } | PipeRequest::RunOther { .. }
    );
    let reused = backend.is_some();
    let live = match backend {
        Some(live) => live,
        None => backend.insert(connect().await?),
    };
    match live.call(request.clone()).await {
        Ok(response) => Ok(response),
        Err(e) => {
            *backend = None;
            if !(reused && repeatable) {
                return Err(e);
            }
            let live = backend.insert(connect().await?);
            let result = live.call(request).await;
            if result.is_err() {
                *backend = None;
            }
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{CommandInfo, MachineInfo, ParamInfo};
    use crate::server::{Handler, serve_connection};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, DuplexStream};

    /// Records requests; fails calls while `broken` is set.
    #[derive(Clone, Default)]
    struct Shared {
        seen: Arc<Mutex<Vec<PipeRequest>>>,
        connects: Arc<Mutex<u32>>,
        refuse_connect: Arc<Mutex<bool>>,
        broken: Arc<Mutex<bool>>,
    }

    struct FakeBackend(Shared);

    impl Backend for FakeBackend {
        fn call(&mut self, request: PipeRequest) -> BoxFuture<'_, Result<PipeResponse, String>> {
            async move {
                if *self.0.broken.lock().unwrap() {
                    return Err("broken".to_string());
                }
                self.0.seen.lock().unwrap().push(request.clone());
                Ok(answer(request))
            }
            .boxed()
        }
    }

    fn answer(request: PipeRequest) -> PipeResponse {
        match request {
            PipeRequest::ListMachines => PipeResponse::Machines {
                machines: vec![MachineInfo {
                    id: "m1".into(),
                    name: "web".into(),
                    folder: Some("prod".into()),
                }],
            },
            PipeRequest::ListCommands => PipeResponse::Commands {
                commands: vec![CommandInfo {
                    id: "c1".into(),
                    name: "Disk".into(),
                    description: "Disk use".into(),
                    template: "df -h {path:path}".into(),
                    params: vec![ParamInfo {
                        name: "path".into(),
                        kind: "a path".into(),
                    }],
                }],
            },
            PipeRequest::Run { command, .. } if command == "bad" => PipeResponse::Error {
                message: "not allowed".into(),
            },
            PipeRequest::Run { params, .. } => PipeResponse::Output {
                text: format!("ran with {}\n[exit status 0]\n", params.len()),
                exit_status: Some(0),
            },
            PipeRequest::RunOther { command_line, .. } => PipeResponse::Output {
                text: format!("other: {command_line}"),
                exit_status: Some(0),
            },
            PipeRequest::Hello { .. } => PipeResponse::Ready,
        }
    }

    #[tokio::test]
    async fn run_other_command_is_forwarded_and_checked() {
        let replies = session(
            &Shared::default(),
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_other_command","arguments":{"machine":"m1","command_line":"uname -a"}}}"#,
                r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_other_command","arguments":{"machine":"m1","command_line":"  "}}}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"run_other_command","arguments":{"machine":"m1"}}}"#,
            ],
        )
        .await;
        assert_eq!(replies[0]["result"]["isError"], false);
        assert_eq!(
            replies[0]["result"]["content"][0]["text"],
            "other: uname -a"
        );
        assert_eq!(replies[1]["result"]["isError"], true);
        assert_eq!(replies[2]["result"]["isError"], true);
    }

    /// Feeds `lines` to the bridge and returns every reply line as JSON.
    async fn session(shared: &Shared, lines: &[&str]) -> Vec<Value> {
        let input: Vec<u8> = lines
            .iter()
            .flat_map(|l| format!("{l}\n").into_bytes())
            .collect();
        let mut output = Vec::new();
        let s = shared.clone();
        run(&input[..], &mut output, move || {
            let s = s.clone();
            async move {
                *s.connects.lock().unwrap() += 1;
                if *s.refuse_connect.lock().unwrap() {
                    Err(NOT_RUNNING.to_string())
                } else {
                    Ok(FakeBackend(s))
                }
            }
        })
        .await;
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    fn call(id: u32, name: &str, args: Value) -> String {
        json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string()
    }

    fn text(reply: &Value) -> (&str, bool) {
        let result = &reply["result"];
        (
            result["content"][0]["text"].as_str().unwrap(),
            result["isError"].as_bool().unwrap(),
        )
    }

    #[tokio::test]
    async fn initialize_negotiates_version() {
        let shared = Shared::default();
        let replies = session(
            &shared,
            &[
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"c","version":"1"}}}"#,
                r#"{"jsonrpc":"2.0","id":"two","method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
                r#"{"jsonrpc":"2.0","id":3,"method":"initialize"}"#,
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#,
            ],
        )
        .await;
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["id"], 1);
        assert_eq!(replies[0]["jsonrpc"], "2.0");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "shellf");
        assert_eq!(
            replies[0]["result"]["capabilities"],
            json!({"tools":{"listChanged":false}})
        );
        assert!(
            replies[0]["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("list_machines")
        );
        assert_eq!(replies[1]["id"], "two");
        assert_eq!(replies[1]["result"]["protocolVersion"], DEFAULT_VERSION);
        assert_eq!(replies[2]["result"]["protocolVersion"], DEFAULT_VERSION);
        assert_eq!(replies[3], json!({"jsonrpc":"2.0","id":4,"result":{}}));
        // Nothing needed the app.
        assert_eq!(*shared.connects.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn tools_list_shape() {
        let replies = session(
            &Shared::default(),
            &[r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#],
        )
        .await;
        let tools = replies[0]["result"]["tools"].as_array().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "list_machines",
                "list_commands",
                "run_command",
                "run_other_command"
            ]
        );
        for tool in tools {
            assert!(!tool["description"].as_str().unwrap().is_empty());
            assert_eq!(tool["inputSchema"]["type"], "object");
            assert_eq!(tool["inputSchema"]["additionalProperties"], false);
        }
        let run = &tools[2]["inputSchema"];
        assert_eq!(run["required"], json!(["machine", "command"]));
        assert_eq!(run["properties"]["machine"]["type"], "string");
        assert_eq!(
            run["properties"]["params"]["additionalProperties"]["type"],
            "string"
        );
    }

    #[tokio::test]
    async fn tool_calls_reach_the_backend() {
        let shared = Shared::default();
        let replies = session(
            &shared,
            &[
                &call(1, "list_machines", json!({})),
                &call(2, "list_commands", Value::Null),
                &call(
                    3,
                    "run_command",
                    json!({"machine":"m1","command":"c1","params":{"path":"/","n":5}}),
                ),
                &call(4, "run_command", json!({"machine":"m1","command":"c1"})),
                &call(5, "run_command", json!({"machine":"m1","command":"bad"})),
            ],
        )
        .await;
        assert_eq!(replies.len(), 5);
        let (t, err) = text(&replies[0]);
        assert!(!err);
        let machines: Vec<MachineInfo> = serde_json::from_str(t).unwrap();
        assert_eq!(machines[0].name, "web");
        assert!(t.contains('\n'), "pretty JSON");
        let (t, err) = text(&replies[1]);
        assert!(!err);
        let commands: Vec<CommandInfo> = serde_json::from_str(t).unwrap();
        assert_eq!(commands[0].id, "c1");
        assert_eq!(text(&replies[2]), ("ran with 2\n[exit status 0]\n", false));
        assert_eq!(text(&replies[3]), ("ran with 0\n[exit status 0]\n", false));
        assert_eq!(text(&replies[4]), ("not allowed", true));
        assert_eq!(replies[4]["id"], 5);

        let seen = shared.seen.lock().unwrap();
        assert_eq!(seen[0], PipeRequest::ListMachines);
        assert_eq!(seen[1], PipeRequest::ListCommands);
        assert_eq!(
            seen[2],
            PipeRequest::Run {
                machine: "m1".into(),
                command: "c1".into(),
                params: [("n".into(), "5".into()), ("path".into(), "/".into())].into(),
            }
        );
        // One connection served everything.
        assert_eq!(*shared.connects.lock().unwrap(), 1);
    }

    #[tokio::test]
    async fn bad_tool_input_is_an_error_result() {
        let shared = Shared::default();
        let replies = session(
            &shared,
            &[
                &call(1, "format_disk", json!({})),
                &call(2, "run_command", json!({"machine":"m1"})),
                &call(
                    3,
                    "run_command",
                    json!({"machine":"m1","command":"c","extra":1}),
                ),
                &call(
                    4,
                    "run_command",
                    json!({"machine":"m1","command":"c","params":{"a":true}}),
                ),
                &call(5, "run_command", json!({"machine":1,"command":"c"})),
                r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{}}"#,
            ],
        )
        .await;
        for reply in &replies[..5] {
            assert!(text(reply).1, "{reply}");
        }
        assert_eq!(replies[5]["error"]["code"], -32602);
        assert!(shared.seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn protocol_errors() {
        let replies = session(
            &Shared::default(),
            &[
                r#"{"jsonrpc":"2.0","id":7,"method":"resources/list"}"#,
                "{not json",
                "",
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#,
                r#"{"jsonrpc":"2.0","method":"tools/list"}"#,
                r#"{"jsonrpc":"2.0","id":8,"result":{}}"#,
                r#"{"jsonrpc":"2.0","id":9}"#,
                "[1,2]",
            ],
        )
        .await;
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["error"]["code"], -32601);
        assert_eq!(replies[0]["id"], 7);
        assert_eq!(replies[1]["error"]["code"], -32700);
        assert_eq!(replies[1]["id"], Value::Null);
        assert_eq!(replies[2]["error"]["code"], -32600);
        assert_eq!(replies[2]["id"], 9);
        assert_eq!(replies[3]["error"]["code"], -32600);
    }

    #[tokio::test]
    async fn connect_failure_then_reconnect() {
        let shared = Shared::default();
        *shared.refuse_connect.lock().unwrap() = true;
        // A backend that refuses until the second call: flip the switch from inside connect.
        let s = shared.clone();
        let input = format!(
            "{}\n{}\n",
            call(1, "list_machines", json!({})),
            call(2, "list_machines", json!({}))
        );
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output, move || {
            let s = s.clone();
            async move {
                let mut n = s.connects.lock().unwrap();
                *n += 1;
                if *n == 1 {
                    Err(NOT_RUNNING.to_string())
                } else {
                    Ok(FakeBackend(s.clone()))
                }
            }
        })
        .await;
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(text(&replies[0]), (NOT_RUNNING, true));
        assert!(!text(&replies[1]).1);
        assert_eq!(*shared.connects.lock().unwrap(), 2);
    }

    #[tokio::test]
    async fn broken_backend_is_replaced() {
        let shared = Shared::default();
        let s = shared.clone();
        let (mut to_bridge, bridge_in) = tokio::io::duplex(4096);
        let (bridge_out, from_bridge) = tokio::io::duplex(4096);
        let task = tokio::spawn(run(bridge_in, bridge_out, move || {
            let s = s.clone();
            async move {
                *s.connects.lock().unwrap() += 1;
                Ok(FakeBackend(s))
            }
        }));
        let mut replies = tokio::io::BufReader::new(from_bridge).lines();
        let mut ask = async |line: String| -> Value {
            to_bridge
                .write_all(format!("{line}\n").as_bytes())
                .await
                .unwrap();
            serde_json::from_str(&replies.next_line().await.unwrap().unwrap()).unwrap()
        };
        assert!(!text(&ask(call(1, "list_machines", json!({}))).await).1);
        // The connection breaks: a run is not repeated, and says so.
        *shared.broken.lock().unwrap() = true;
        let reply = ask(call(2, "run_command", json!({"machine":"m","command":"c"}))).await;
        assert_eq!(text(&reply), ("broken", true));
        // A list call on a stale connection gets one fresh try.
        let reply = ask(call(3, "list_commands", json!({}))).await;
        assert!(text(&reply).1);
        *shared.broken.lock().unwrap() = false;
        assert!(!text(&ask(call(4, "list_commands", json!({}))).await).1);
        drop(to_bridge);
        task.await.unwrap();
        // 1 (first), 2 (after the failed run), 3 (fresh try of the list call fails too, so
        // the 4th call connects again).
        assert_eq!(*shared.connects.lock().unwrap(), 3);
    }

    struct AppHandler;

    impl Handler for AppHandler {
        fn handle(&self, request: PipeRequest) -> BoxFuture<'static, PipeResponse> {
            async move { answer(request) }.boxed()
        }
    }

    fn pipe_pair(token: &'static str) -> DuplexStream {
        let (client, server) = tokio::io::duplex(4096);
        tokio::spawn(async move { serve_connection(server, token, Arc::new(AppHandler)).await });
        client
    }

    #[tokio::test]
    async fn end_to_end() {
        let input = [
            r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#.to_string(),
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#.to_string(),
            call(1, "list_machines", json!({})),
            call(2, "run_command", json!({"machine":"m1","command":"c1","params":{"path":"/"}})),
            call(3, "run_command", json!({"machine":"m1","command":"bad"})),
        ]
        .join("\n");
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output, || async {
            StreamBackend::connect(pipe_pair("tok"), "tok").await
        })
        .await;
        let replies: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
        assert!(text(&replies[1]).0.contains("\"web\""));
        assert_eq!(text(&replies[2]), ("ran with 1\n[exit status 0]\n", false));
        assert_eq!(text(&replies[3]), ("not allowed", true));
    }

    #[tokio::test]
    async fn end_to_end_wrong_token() {
        let input = call(1, "list_machines", json!({}));
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output, || async {
            StreamBackend::connect(pipe_pair("right"), "wrong").await
        })
        .await;
        let reply: Value = serde_json::from_slice(&output).unwrap();
        let (t, err) = text(&reply);
        assert!(err);
        assert!(t.contains("did not accept the token"));
        assert!(!t.contains("wrong"));
    }

    #[tokio::test]
    async fn stream_backend_sees_closed_pipe() {
        let (client, server) = tokio::io::duplex(64);
        drop(server);
        let err = StreamBackend::connect(client, "t").await.unwrap_err();
        assert_eq!(err, NOT_RUNNING);
        // A server that hangs up after Ready loses the call.
        let (client, server) = tokio::io::duplex(1024);
        tokio::spawn(async move {
            let (r, mut w) = tokio::io::split(server);
            let mut r = tokio::io::BufReader::new(r);
            let mut line = String::new();
            r.read_line(&mut line).await.unwrap();
            w.write_all(&encode_line(&PipeResponse::Ready))
                .await
                .unwrap();
            line.clear();
            r.read_line(&mut line).await.unwrap();
        });
        let mut backend = StreamBackend::connect(client, "t").await.unwrap();
        let err = backend.call(PipeRequest::ListMachines).await.unwrap_err();
        assert_eq!(err, LOST);
    }
}
