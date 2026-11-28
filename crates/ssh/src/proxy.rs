//! Proxies for the first hop (spec F2 "Connection": HTTP, SOCKS4 and SOCKS5). The proxy
//! is asked to open a TCP stream to the first SSH server; the SSH session then runs inside
//! that stream. Error texts are fixed sentences without hosts or addresses (decision 047).

use std::fmt;

use shellf_core::SecretString;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Which proxy protocol to speak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    /// HTTP `CONNECT` (with Basic login when a user is set).
    Http,
    /// SOCKS4a: the proxy resolves the name; a user id is sent, no password.
    Socks4,
    /// SOCKS5 with no login or user name and password (RFC 1929).
    Socks5,
}

/// A proxy for the first hop. `Debug` hides the address, user and password.
#[derive(Clone)]
pub struct Proxy {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<SecretString>,
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proxy")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Why a proxy handshake failed: one plain sentence.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct ProxyError(pub String);

fn err(text: &str) -> ProxyError {
    ProxyError(text.to_owned())
}

fn io_err(_: std::io::Error) -> ProxyError {
    err("The proxy closed the connection during the handshake.")
}

/// Asks the proxy on `stream` to connect to `host:port`. On success the stream carries the
/// connection to the target.
pub async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    proxy: &Proxy,
    host: &str,
    port: u16,
) -> Result<(), ProxyError> {
    match proxy.kind {
        ProxyKind::Http => http_connect(stream, proxy, host, port).await,
        ProxyKind::Socks4 => socks4(stream, proxy, host, port).await,
        ProxyKind::Socks5 => socks5(stream, proxy, host, port).await,
    }
}

/// `host:port` as a request target, with brackets around IPv6 literals.
fn authority(host: &str, port: u16) -> String {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn valid_target(host: &str) -> Result<(), ProxyError> {
    if host.is_empty() || host.len() > 255 || host.chars().any(|c| c.is_control() || c == ' ') {
        return Err(err("The server name cannot be sent through the proxy."));
    }
    Ok(())
}

async fn http_connect<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    proxy: &Proxy,
    host: &str,
    port: u16,
) -> Result<(), ProxyError> {
    use base64ct::{Base64, Encoding};
    use zeroize::Zeroize;
    valid_target(host)?;
    let target = authority(host, port);
    let mut request = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n");
    if let Some(user) = &proxy.user {
        let password = proxy.password.as_ref().map_or("", |p| p.expose());
        let mut plain = format!("{user}:{password}");
        request.push_str("Proxy-Authorization: Basic ");
        let encoded = zeroize::Zeroizing::new(Base64::encode_string(plain.as_bytes()));
        request.push_str(&encoded);
        request.push_str("\r\n");
        plain.zeroize();
    }
    request.push_str("\r\n");
    let sent = stream.write_all(request.as_bytes()).await;
    request.zeroize();
    sent.map_err(io_err)?;
    stream.flush().await.map_err(io_err)?;

    // Read the reply headers byte by byte so nothing after them is consumed.
    let mut head = Vec::with_capacity(256);
    loop {
        let byte = stream.read_u8().await.map_err(io_err)?;
        head.push(byte);
        if head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n") {
            break;
        }
        if head.len() > 16 * 1024 {
            return Err(err("The proxy sent a reply shellf does not understand."));
        }
    }
    http_status(&head)
}

/// Checks the status line of an HTTP proxy reply.
fn http_status(head: &[u8]) -> Result<(), ProxyError> {
    let line = head.split(|&b| b == b'\n').next().unwrap_or_default();
    let line = String::from_utf8_lossy(line);
    let mut parts = line.split_whitespace();
    let (Some(version), Some(code)) = (parts.next(), parts.next()) else {
        return Err(err("The proxy sent a reply shellf does not understand."));
    };
    if !version.starts_with("HTTP/") {
        return Err(err("The proxy sent a reply shellf does not understand."));
    }
    match code {
        c if c.starts_with('2') => Ok(()),
        "407" => Err(err("The proxy refused the login (wrong user or password).")),
        "403" | "405" => Err(err("The proxy does not allow connections to this server.")),
        "502" | "503" | "504" => Err(err("The proxy could not reach the server.")),
        _ => Err(err("The proxy refused the connection.")),
    }
}

async fn socks4<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    proxy: &Proxy,
    host: &str,
    port: u16,
) -> Result<(), ProxyError> {
    stream
        .write_all(&socks4_request(proxy.user.as_deref(), host, port)?)
        .await
        .map_err(io_err)?;
    let mut reply = [0u8; 8];
    stream.read_exact(&mut reply).await.map_err(io_err)?;
    match reply[1] {
        0x5a => Ok(()),
        0x5c | 0x5d => Err(err("The proxy refused the user id.")),
        _ => Err(err(
            "The proxy refused the connection or could not reach the server.",
        )),
    }
}

/// A SOCKS4 request: an IPv4 address directly, a name as SOCKS4a.
fn socks4_request(user: Option<&str>, host: &str, port: u16) -> Result<Vec<u8>, ProxyError> {
    valid_target(host)?;
    let mut out = vec![4, 1];
    out.extend_from_slice(&port.to_be_bytes());
    let ip: Option<std::net::Ipv4Addr> = host.parse().ok();
    match ip {
        Some(ip) => out.extend_from_slice(&ip.octets()),
        None if host.contains(':') => {
            return Err(err("SOCKS4 proxies cannot connect to IPv6 addresses."));
        }
        None => out.extend_from_slice(&[0, 0, 0, 1]),
    }
    let user = user.unwrap_or_default();
    if user.contains('\0') {
        return Err(err("The proxy user id is not valid."));
    }
    out.extend_from_slice(user.as_bytes());
    out.push(0);
    if ip.is_none() {
        out.extend_from_slice(host.as_bytes());
        out.push(0);
    }
    Ok(out)
}

/// A SOCKS5 address: IPv4, IPv6 or a name.
pub(crate) fn socks5_address(host: &str, port: u16) -> Result<Vec<u8>, ProxyError> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let mut out = Vec::new();
    match bare.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => {
            out.push(1);
            out.extend_from_slice(&ip.octets());
        }
        Ok(std::net::IpAddr::V6(ip)) => {
            out.push(4);
            out.extend_from_slice(&ip.octets());
        }
        Err(_) => {
            valid_target(bare)?;
            out.push(3);
            out.push(u8::try_from(bare.len()).map_err(|_| err("The server name is too long."))?);
            out.extend_from_slice(bare.as_bytes());
        }
    }
    out.extend_from_slice(&port.to_be_bytes());
    Ok(out)
}

async fn socks5<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    proxy: &Proxy,
    host: &str,
    port: u16,
) -> Result<(), ProxyError> {
    let login = proxy.user.is_some();
    let greeting: &[u8] = if login { &[5, 2, 0, 2] } else { &[5, 1, 0] };
    stream.write_all(greeting).await.map_err(io_err)?;
    let mut choice = [0u8; 2];
    stream.read_exact(&mut choice).await.map_err(io_err)?;
    if choice[0] != 5 {
        return Err(err("The proxy is not a SOCKS5 proxy."));
    }
    match choice[1] {
        0 => {}
        2 if login => {
            use zeroize::Zeroize;
            let user = proxy.user.as_deref().unwrap_or_default();
            let password = proxy.password.as_ref().map_or("", |p| p.expose());
            let (Ok(ulen), Ok(plen)) = (u8::try_from(user.len()), u8::try_from(password.len()))
            else {
                return Err(err("The proxy user name or password is too long."));
            };
            let mut auth = vec![1, ulen];
            auth.extend_from_slice(user.as_bytes());
            auth.push(plen);
            auth.extend_from_slice(password.as_bytes());
            let sent = stream.write_all(&auth).await;
            auth.zeroize();
            sent.map_err(io_err)?;
            let mut status = [0u8; 2];
            stream.read_exact(&mut status).await.map_err(io_err)?;
            if status[1] != 0 {
                return Err(err("The proxy refused the login (wrong user or password)."));
            }
        }
        2 | 0xff if !login => {
            return Err(err(
                "The proxy needs a login; add a proxy user and password.",
            ));
        }
        _ => return Err(err("The proxy accepts no login method shellf offers.")),
    }
    let mut request = vec![5, 1, 0];
    request.extend_from_slice(&socks5_address(host, port)?);
    stream.write_all(&request).await.map_err(io_err)?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await.map_err(io_err)?;
    if head[1] != 0 {
        return Err(err(match head[1] {
            2 => "The proxy does not allow connections to this server.",
            3 | 4 => "The proxy cannot reach the server's network.",
            5 => "The server refused the proxy's connection.",
            _ => "The proxy could not connect to the server.",
        }));
    }
    // Skip the bound address.
    let skip = match head[3] {
        1 => 4,
        4 => 16,
        3 => usize::from(stream.read_u8().await.map_err(io_err)?),
        _ => return Err(err("The proxy sent a reply shellf does not understand.")),
    };
    let mut rest = vec![0u8; skip + 2];
    stream.read_exact(&mut rest).await.map_err(io_err)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proxy(kind: ProxyKind, user: Option<&str>, password: Option<&str>) -> Proxy {
        Proxy {
            kind,
            host: "proxy".into(),
            port: 1080,
            user: user.map(str::to_owned),
            password: password.map(|p| SecretString::new(p.to_owned())),
        }
    }

    #[test]
    fn debug_hides_everything_but_the_kind() {
        let text = format!(
            "{:?}",
            proxy(ProxyKind::Http, Some("alice"), Some("hunter2"))
        );
        assert!(!text.contains("alice") && !text.contains("hunter2") && !text.contains("proxy\""));
    }

    #[test]
    fn http_status_lines() {
        assert!(http_status(b"HTTP/1.1 200 Connection established\r\n\r\n").is_ok());
        assert!(http_status(b"HTTP/1.0 200 OK\r\n\r\n").is_ok());
        assert!(
            http_status(b"HTTP/1.1 407 Proxy Auth\r\n\r\n")
                .unwrap_err()
                .0
                .contains("login")
        );
        assert!(http_status(b"SSH-2.0-x\r\n\r\n").is_err());
        assert!(http_status(b"HTTP/1.1 502 Bad\r\n\r\n").is_err());
    }

    #[test]
    fn socks4_requests() {
        assert_eq!(
            socks4_request(Some("u"), "10.0.0.1", 22).unwrap(),
            vec![4, 1, 0, 22, 10, 0, 0, 1, b'u', 0]
        );
        assert_eq!(
            socks4_request(None, "db", 2222).unwrap(),
            vec![4, 1, 8, 174, 0, 0, 0, 1, 0, b'd', b'b', 0]
        );
        assert!(socks4_request(None, "::1", 22).is_err());
    }

    #[test]
    fn socks5_addresses() {
        assert_eq!(
            socks5_address("1.2.3.4", 22).unwrap(),
            vec![1, 1, 2, 3, 4, 0, 22]
        );
        assert_eq!(
            socks5_address("ab", 22).unwrap(),
            vec![3, 2, b'a', b'b', 0, 22]
        );
        assert_eq!(socks5_address("[::1]", 22).unwrap()[0], 4);
        assert!(socks5_address("a b", 22).is_err());
    }

    async fn serve(script: Vec<(Vec<u8>, Vec<u8>)>) -> tokio::io::DuplexStream {
        let (client, mut server) = tokio::io::duplex(4096);
        tokio::spawn(async move {
            for (expect, answer) in script {
                let mut got = vec![0u8; expect.len()];
                server.read_exact(&mut got).await.unwrap();
                assert_eq!(got, expect);
                server.write_all(&answer).await.unwrap();
            }
            let _ = server.write_all(b"SSH").await;
        });
        client
    }

    #[tokio::test]
    async fn http_connect_with_login() {
        let request =
            b"CONNECT h:22 HTTP/1.1\r\nHost: h:22\r\nProxy-Authorization: Basic dTpw\r\n\r\n";
        let mut s = serve(vec![(
            request.to_vec(),
            b"HTTP/1.1 200 OK\r\nX: y\r\n\r\n".to_vec(),
        )])
        .await;
        handshake(
            &mut s,
            &proxy(ProxyKind::Http, Some("u"), Some("p")),
            "h",
            22,
        )
        .await
        .unwrap();
        let mut rest = [0u8; 3];
        s.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"SSH");
    }

    #[tokio::test]
    async fn socks5_with_login_and_name() {
        let mut s = serve(vec![
            (vec![5, 2, 0, 2], vec![5, 2]),
            (vec![1, 1, b'u', 1, b'p'], vec![1, 0]),
            (
                vec![5, 1, 0, 3, 1, b'h', 0, 22],
                vec![5, 0, 0, 1, 127, 0, 0, 1, 0, 1],
            ),
        ])
        .await;
        handshake(
            &mut s,
            &proxy(ProxyKind::Socks5, Some("u"), Some("p")),
            "h",
            22,
        )
        .await
        .unwrap();
        let mut rest = [0u8; 3];
        s.read_exact(&mut rest).await.unwrap();
        assert_eq!(&rest, b"SSH");
    }

    #[tokio::test]
    async fn socks5_refusals_are_plain() {
        let mut s = serve(vec![(vec![5, 1, 0], vec![5, 0xff])]).await;
        let e = handshake(&mut s, &proxy(ProxyKind::Socks5, None, None), "h", 22)
            .await
            .unwrap_err();
        assert!(e.0.contains("needs a login"));
        let mut s = serve(vec![
            (vec![5, 1, 0], vec![5, 0]),
            (vec![5, 1, 0, 3, 1, b'h', 0, 22], vec![5, 5, 0, 1]),
        ])
        .await;
        let e = handshake(&mut s, &proxy(ProxyKind::Socks5, None, None), "h", 22)
            .await
            .unwrap_err();
        assert!(e.0.contains("refused"));
    }

    #[tokio::test]
    async fn socks4a_by_name() {
        let mut s = serve(vec![(
            vec![4, 1, 0, 22, 0, 0, 0, 1, 0, b'h', 0],
            vec![0, 0x5a, 0, 0, 0, 0, 0, 0],
        )])
        .await;
        handshake(&mut s, &proxy(ProxyKind::Socks4, None, None), "h", 22)
            .await
            .unwrap();
    }
}
