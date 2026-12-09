//! The pipe protocol between the bridge (`shellf.exe mcp`) and the shellf app: JSON, one
//! object per line. The bridge sends [`PipeRequest`]s, the app answers each with one
//! [`PipeResponse`]. The first request must be [`PipeRequest::Hello`] with the token.

use std::collections::BTreeMap;
use std::fmt;
use std::io;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use zeroize::Zeroizing;

/// Longest line either side accepts; longer lines are a protocol error.
pub const MAX_LINE: usize = 4 * 1024 * 1024;

/// A request from the bridge to the app.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum PipeRequest {
    /// Must come first: proves the bridge was set up by the user.
    Hello { token: String },
    /// The machines the user picked for AI access.
    ListMachines,
    /// The commands the user allowed.
    ListCommands,
    /// Runs one allowed command on one picked machine.
    Run {
        machine: String,
        command: String,
        #[serde(default)]
        params: BTreeMap<String, String>,
    },
    /// Runs a command line that is not in the allowed list: shellf asks the user first,
    /// every time.
    RunOther {
        machine: String,
        command_line: String,
    },
}

impl fmt::Debug for PipeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PipeRequest::Hello { .. } => f
                .debug_struct("Hello")
                .field("token", &"<redacted>")
                .finish(),
            PipeRequest::ListMachines => f.write_str("ListMachines"),
            PipeRequest::ListCommands => f.write_str("ListCommands"),
            PipeRequest::Run { params, .. } => f
                .debug_struct("Run")
                .field("machine", &"<redacted>")
                .field("command", &"<redacted>")
                .field("params", &format_args!("<{} redacted>", params.len()))
                .finish(),
            PipeRequest::RunOther { .. } => f
                .debug_struct("RunOther")
                .field("machine", &"<redacted>")
                .field("command_line", &"<redacted>")
                .finish(),
        }
    }
}

/// A machine the AI may use.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MachineInfo {
    pub id: String,
    pub name: String,
    pub folder: Option<String>,
}

/// A command the AI may run.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CommandInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    pub template: String,
    pub params: Vec<ParamInfo>,
}

/// One parameter of a command; `kind` is [`crate::ParamKind::describe`].
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ParamInfo {
    pub name: String,
    pub kind: String,
}

/// The app's answer to one request.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum PipeResponse {
    Ready,
    Machines {
        machines: Vec<MachineInfo>,
    },
    Commands {
        commands: Vec<CommandInfo>,
    },
    Output {
        text: String,
        exit_status: Option<i32>,
    },
    Error {
        message: String,
    },
}

/// JSON plus `\n`.
pub fn encode_line<T: Serialize>(value: &T) -> Vec<u8> {
    // Our types only hold strings, numbers and maps with string keys, so this cannot fail.
    let mut line = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    line.push(b'\n');
    line
}

/// The named pipe for the current Windows user: `\\.\pipe\shellf-mcp-<USERNAME>`.
pub fn pipe_name() -> String {
    pipe_name_for(std::env::var("USERNAME").ok().as_deref())
}

/// [`pipe_name`] for a given user name: reduced to `[A-Za-z0-9_-]`, `user` if that leaves
/// nothing.
pub fn pipe_name_for(user: Option<&str>) -> String {
    let clean: String = user
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    let user = if clean.is_empty() { "user" } else { &clean };
    format!(r"\\.\pipe\shellf-mcp-{user}")
}

/// The result of reading one line with a length limit.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LineRead {
    /// End of input before any byte.
    Eof,
    /// A line is in the buffer (without `\n` or `\r\n`).
    Line,
    /// The line was longer than the limit; it was skipped.
    TooLong,
}

/// Reads one line of at most `max` bytes into `buf` (cleared first). A longer line is read
/// to its end and dropped.
pub(crate) async fn read_line_limited<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max: usize,
) -> io::Result<LineRead> {
    buf.clear();
    let mut too_long = false;
    let mut any = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            return Ok(if too_long {
                LineRead::TooLong
            } else if any {
                LineRead::Line
            } else {
                LineRead::Eof
            });
        }
        any = true;
        let (chunk, used, done) = match available.iter().position(|b| *b == b'\n') {
            Some(i) => (&available[..i], i + 1, true),
            None => (available, available.len(), false),
        };
        if !too_long {
            if buf.len() + chunk.len() > max {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(used);
        if done {
            if too_long {
                return Ok(LineRead::TooLong);
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(LineRead::Line);
        }
    }
}

/// Reads one line (up to [`MAX_LINE`]) and parses it; `None` on end of input. A line that
/// is too long or not the expected JSON is an `InvalidData` error. The line buffer is wiped
/// afterwards, as it may hold the token.
pub async fn read_message<T: DeserializeOwned, R: AsyncBufRead + Unpin>(
    reader: &mut R,
) -> io::Result<Option<T>> {
    let mut buf = Zeroizing::new(Vec::new());
    match read_line_limited(reader, &mut buf, MAX_LINE).await? {
        LineRead::Eof => Ok(None),
        LineRead::TooLong => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message line is too long",
        )),
        LineRead::Line => serde_json::from_slice(&buf).map(Some).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "message is not valid for this protocol",
            )
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    fn sample_requests() -> Vec<PipeRequest> {
        vec![
            PipeRequest::Hello {
                token: "secret-token".into(),
            },
            PipeRequest::ListMachines,
            PipeRequest::ListCommands,
            PipeRequest::Run {
                machine: "m1".into(),
                command: "c1".into(),
                params: [("unit".to_string(), "nginx".to_string())].into(),
            },
        ]
    }

    fn sample_responses() -> Vec<PipeResponse> {
        vec![
            PipeResponse::Ready,
            PipeResponse::Machines {
                machines: vec![MachineInfo {
                    id: "m1".into(),
                    name: "web".into(),
                    folder: Some("prod".into()),
                }],
            },
            PipeResponse::Commands {
                commands: vec![CommandInfo {
                    id: "c1".into(),
                    name: "Status".into(),
                    description: "Service status".into(),
                    template: "systemctl status {unit}".into(),
                    params: vec![ParamInfo {
                        name: "unit".into(),
                        kind: "a word".into(),
                    }],
                }],
            },
            PipeResponse::Output {
                text: "ok\n".into(),
                exit_status: Some(0),
            },
            PipeResponse::Output {
                text: String::new(),
                exit_status: None,
            },
            PipeResponse::Error {
                message: "no".into(),
            },
        ]
    }

    #[tokio::test]
    async fn round_trips_through_lines() {
        let mut bytes = Vec::new();
        for r in sample_requests() {
            bytes.extend(encode_line(&r));
        }
        let mut reader = BufReader::new(&bytes[..]);
        for r in sample_requests() {
            let got: PipeRequest = read_message(&mut reader).await.unwrap().unwrap();
            assert_eq!(got, r);
        }
        assert!(
            read_message::<PipeRequest, _>(&mut reader)
                .await
                .unwrap()
                .is_none()
        );

        let mut bytes = Vec::new();
        for r in sample_responses() {
            bytes.extend(encode_line(&r));
        }
        let mut reader = BufReader::new(&bytes[..]);
        for r in sample_responses() {
            let got: PipeResponse = read_message(&mut reader).await.unwrap().unwrap();
            assert_eq!(got, r);
        }
    }

    #[test]
    fn wire_format() {
        assert_eq!(
            encode_line(&PipeRequest::ListMachines),
            b"{\"op\":\"list_machines\"}\n"
        );
        assert_eq!(
            encode_line(&PipeResponse::Ready),
            b"{\"result\":\"ready\"}\n"
        );
        let run: PipeRequest =
            serde_json::from_str(r#"{"op":"run","machine":"m","command":"c"}"#).unwrap();
        assert_eq!(
            run,
            PipeRequest::Run {
                machine: "m".into(),
                command: "c".into(),
                params: BTreeMap::new()
            }
        );
    }

    #[test]
    fn debug_redacts() {
        let text = format!("{:?}", sample_requests());
        assert!(!text.contains("secret-token"));
        assert!(!text.contains("nginx"));
        assert!(!text.contains("unit"));
        assert!(!text.contains("m1"));
        assert!(text.contains("Hello") && text.contains("<1 redacted>"));
    }

    #[tokio::test]
    async fn bad_and_long_lines() {
        let mut reader = BufReader::new(&b"not json\n{\"op\":\"list_commands\"}\r\n"[..]);
        let err = read_message::<PipeRequest, _>(&mut reader)
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        let ok: PipeRequest = read_message(&mut reader).await.unwrap().unwrap();
        assert_eq!(ok, PipeRequest::ListCommands);

        let mut long = vec![b'x'; 100];
        long.extend(b"\nabc\n");
        let mut reader = BufReader::with_capacity(16, &long[..]);
        let mut buf = Vec::new();
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 50).await.unwrap(),
            LineRead::TooLong
        );
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 50).await.unwrap(),
            LineRead::Line
        );
        assert_eq!(buf, b"abc");
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 50).await.unwrap(),
            LineRead::Eof
        );
        // A last line without a newline still counts.
        let mut reader = BufReader::new(&b"tail"[..]);
        assert_eq!(
            read_line_limited(&mut reader, &mut buf, 50).await.unwrap(),
            LineRead::Line
        );
        assert_eq!(buf, b"tail");
    }

    #[test]
    fn pipe_names() {
        assert_eq!(pipe_name_for(Some("Anna")), r"\\.\pipe\shellf-mcp-Anna");
        assert_eq!(
            pipe_name_for(Some("a b\\c.d-é_")),
            r"\\.\pipe\shellf-mcp-abcd-_"
        );
        assert_eq!(pipe_name_for(Some("ééé")), r"\\.\pipe\shellf-mcp-user");
        assert_eq!(pipe_name_for(None), r"\\.\pipe\shellf-mcp-user");
    }
}
