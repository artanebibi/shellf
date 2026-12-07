//! The app side of the pipe: checks the token, then hands each request to a [`Handler`].

use std::sync::Arc;

use futures::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use zeroize::Zeroize;

use crate::protocol::{PipeRequest, PipeResponse, encode_line, read_message};

/// What the app does with a request.
pub trait Handler: Send + Sync + 'static {
    /// Called for every request after a good Hello (never for Hello itself).
    fn handle(&self, request: PipeRequest) -> BoxFuture<'static, PipeResponse>;
}

/// Compares two byte strings in time that depends only on their lengths. An empty
/// expected token never matches.
fn same_token(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = given.len() ^ expected.len();
    for i in 0..given.len().max(expected.len()) {
        let a = given.get(i).copied().unwrap_or(0);
        let b = expected.get(i).copied().unwrap_or(0);
        diff |= usize::from(a ^ b);
    }
    std::hint::black_box(diff) == 0 && !expected.is_empty()
}

fn error(message: &str) -> PipeResponse {
    PipeResponse::Error {
        message: message.to_string(),
    }
}

/// Serves one connection: the first line must be Hello with a token equal to `token`
/// (answered with Ready); anything else is answered with Error "wrong token" and the
/// connection closes. Then each request is answered in order. Ends on end of input, an IO
/// error or a malformed line.
pub async fn serve_connection<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    token: &str,
    handler: Arc<dyn Handler>,
) {
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = BufReader::new(read);

    let accepted = match read_message::<PipeRequest, _>(&mut reader).await {
        Ok(Some(PipeRequest::Hello { token: mut given })) => {
            let ok = same_token(given.as_bytes(), token.as_bytes());
            given.zeroize();
            ok
        }
        Ok(Some(_)) | Err(_) => false,
        Ok(None) => return,
    };
    let first = if accepted {
        PipeResponse::Ready
    } else {
        log::warn!("AI access: a client gave a wrong token");
        error("wrong token")
    };
    if send(&mut write, &first).await.is_err() || !accepted {
        let _ = write.shutdown().await;
        return;
    }

    loop {
        let response = match read_message::<PipeRequest, _>(&mut reader).await {
            Ok(Some(PipeRequest::Hello { mut token })) => {
                token.zeroize();
                error("already connected")
            }
            Ok(Some(request)) => handler.handle(request).await,
            Ok(None) => break,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::InvalidData {
                    let _ = send(&mut write, &error("bad request")).await;
                }
                break;
            }
        };
        if send(&mut write, &response).await.is_err() {
            break;
        }
    }
    let _ = write.shutdown().await;
}

async fn send<W: AsyncWrite + Unpin>(
    write: &mut W,
    response: &PipeResponse,
) -> std::io::Result<()> {
    write.write_all(&encode_line(response)).await?;
    write.flush().await
}

#[cfg(windows)]
pub use windows_pipe::{PipeServer, listen};

#[cfg(windows)]
mod windows_pipe {
    use std::sync::Arc;

    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use tokio::sync::watch;
    use zeroize::Zeroizing;

    use super::{Handler, serve_connection};
    use crate::protocol::pipe_name;

    /// Windows' ERROR_ACCESS_DENIED: what `first_pipe_instance` gives when the name is taken.
    const ERROR_ACCESS_DENIED: i32 = 5;

    /// The running pipe listener. Stops when dropped.
    pub struct PipeServer {
        stop: watch::Sender<bool>,
    }

    impl PipeServer {
        /// Stops listening and closes every open connection.
        pub fn stop(&self) {
            let _ = self.stop.send(true);
        }
    }

    impl Drop for PipeServer {
        fn drop(&mut self) {
            self.stop();
        }
    }

    impl std::fmt::Debug for PipeServer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("PipeServer")
        }
    }

    fn create(first: bool) -> std::io::Result<NamedPipeServer> {
        ServerOptions::new()
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .create(pipe_name())
    }

    /// Listens on [`pipe_name`] until the returned handle is dropped or stopped; each
    /// client gets its own task on `rt`.
    pub fn listen(
        rt: &tokio::runtime::Handle,
        token: Zeroizing<String>,
        handler: Arc<dyn Handler>,
    ) -> Result<PipeServer, String> {
        let _guard = rt.enter();
        let mut server = create(true).map_err(|e| {
            if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) {
                "another shellf already serves AI access".to_string()
            } else {
                format!("could not open the AI access pipe ({})", e.kind())
            }
        })?;
        let (stop, mut stopped) = watch::channel(false);
        let token = Arc::new(token);
        rt.spawn(async move {
            loop {
                tokio::select! {
                    _ = stopped.changed() => break,
                    connected = server.connect() => {
                        if connected.is_err() {
                            // The client went away before we saw it; open a fresh instance.
                            server = match create(false) {
                                Ok(next) => next,
                                Err(_) => break,
                            };
                            continue;
                        }
                    }
                }
                let next = match create(false) {
                    Ok(next) => next,
                    Err(_) => {
                        log::warn!("AI access: could not open the next pipe instance");
                        break;
                    }
                };
                let client = std::mem::replace(&mut server, next);
                let token = token.clone();
                let handler = handler.clone();
                let mut stopped = stopped.clone();
                tokio::spawn(async move {
                    tokio::select! {
                        _ = stopped.changed() => {}
                        _ = serve_connection(client, token.as_str(), handler) => {}
                    }
                });
            }
        });
        Ok(PipeServer { stop })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::MachineInfo;
    use futures::FutureExt;
    use tokio::io::AsyncReadExt;

    struct Fake;

    impl Handler for Fake {
        fn handle(&self, request: PipeRequest) -> BoxFuture<'static, PipeResponse> {
            async move {
                match request {
                    PipeRequest::ListMachines => PipeResponse::Machines {
                        machines: vec![MachineInfo {
                            id: "m1".into(),
                            name: "web".into(),
                            folder: None,
                        }],
                    },
                    PipeRequest::Run { params, .. } => PipeResponse::Output {
                        text: format!("{} params", params.len()),
                        exit_status: Some(0),
                    },
                    _ => error("nope"),
                }
            }
            .boxed()
        }
    }

    async fn exchange(lines: &[&str], token: &str) -> Vec<PipeResponse> {
        let (client, server) = tokio::io::duplex(1024);
        let token = token.to_string();
        let task =
            tokio::spawn(async move { serve_connection(server, &token, Arc::new(Fake)).await });
        let (mut read, mut write) = tokio::io::split(client);
        for line in lines {
            write.write_all(line.as_bytes()).await.unwrap();
            write.write_all(b"\n").await.unwrap();
        }
        write.shutdown().await.unwrap();
        let mut out = String::new();
        read.read_to_string(&mut out).await.unwrap();
        task.await.unwrap();
        out.lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[tokio::test]
    async fn good_token_then_answers() {
        let got = exchange(
            &[
                r#"{"op":"hello","token":"t0k"}"#,
                r#"{"op":"list_machines"}"#,
                r#"{"op":"run","machine":"m1","command":"c","params":{"a":"1"}}"#,
                r#"{"op":"hello","token":"t0k"}"#,
                r#"{"op":"list_commands"}"#,
            ],
            "t0k",
        )
        .await;
        assert_eq!(got.len(), 5);
        assert_eq!(got[0], PipeResponse::Ready);
        assert!(matches!(&got[1], PipeResponse::Machines { machines } if machines.len() == 1));
        assert_eq!(
            got[2],
            PipeResponse::Output {
                text: "1 params".into(),
                exit_status: Some(0)
            }
        );
        assert_eq!(got[3], error("already connected"));
        assert_eq!(got[4], error("nope"));
    }

    #[tokio::test]
    async fn wrong_token_is_refused_and_closed() {
        for first in [
            r#"{"op":"hello","token":"t0K"}"#,
            r#"{"op":"hello","token":"t0k2"}"#,
            r#"{"op":"hello","token":""}"#,
            r#"{"op":"list_machines"}"#,
            "garbage",
        ] {
            let got = exchange(&[first, r#"{"op":"list_machines"}"#], "t0k").await;
            assert_eq!(got, vec![error("wrong token")], "{first}");
        }
    }

    #[tokio::test]
    async fn empty_expected_token_never_matches() {
        let got = exchange(&[r#"{"op":"hello","token":""}"#], "").await;
        assert_eq!(got, vec![error("wrong token")]);
    }

    #[tokio::test]
    async fn bad_line_after_hello_ends_connection() {
        let got = exchange(
            &[
                r#"{"op":"hello","token":"t"}"#,
                "{",
                r#"{"op":"list_machines"}"#,
            ],
            "t",
        )
        .await;
        assert_eq!(got, vec![PipeResponse::Ready, error("bad request")]);
    }

    #[test]
    fn token_comparison() {
        assert!(same_token(b"abc", b"abc"));
        assert!(!same_token(b"abd", b"abc"));
        assert!(!same_token(b"ab", b"abc"));
        assert!(!same_token(b"abcd", b"abc"));
        assert!(!same_token(b"", b""));
    }
}
