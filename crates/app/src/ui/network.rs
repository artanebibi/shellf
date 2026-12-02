//! The Network tab (decision 194): a playground for TCP, UDP and quick checks, so ports and
//! payloads can be tried without typing commands. Tools on the left, the chosen one on the
//! right:
//!
//! - Quick checks: port check (a list or ranges), ping and name lookup for one host.
//! - TCP client: connect, send text or hex (once or on a timer), see what comes back;
//!   telnet mode answers the server's option questions so telnet services work too.
//! - TCP server: listen on a port, see every client and what it sends, answer one client or
//!   all of them, echo back automatically (like TCP Test Tool, Hercules or Packet Sender).
//! - UDP: a socket that sends to a host and port and shows every datagram that arrives.
//!
//! Every connection is one the user starts here (hard rule 4). Hosts, addresses and
//! payloads stay in memory: nothing is saved, and everything stops when the view goes
//! away (on lock the workspace and this view are dropped, which closes every socket).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use futures::StreamExt;
use gpui::{
    ClickEvent, Context, Entity, FocusHandle, Focusable, FontWeight, SharedString, Subscription,
    Task, UniformListScrollHandle, Window, div, prelude::*, uniform_list,
};
use shellf_net::{
    ConnId, DisplayFormat, InputFormat, LineEnding, LinkHandle, LinkOptions, NetEvent, ScanEvent,
    ScanHandle, SendTarget, encode, parse_port, parse_ports, render,
};

use super::icon::{Icon, icon};
use super::text_field::{TextField, TextFieldEvent};
use super::theme::{self, px};
use super::widgets::{
    ButtonKind, button, checkbox, chip, error_text, icon_button, paragraph, section_label,
    subheading, tooltip, truncated,
};
use crate::services::Services;

/// The log keeps this many lines per tool; older ones drop off the top.
const MAX_LOG: usize = 5000;
const LOG_ROW: f32 = 20.0;
/// Connect timeout for the TCP client and each port of a port check.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PORT_TIMEOUT: Duration = Duration::from_millis(1500);
/// Ping: this many echo requests, one a second.
const PINGS: usize = 4;
/// The repeat timer's shortest interval.
const MIN_REPEAT_MS: u64 = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    TcpClient,
    TcpServer,
    Udp,
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::TcpClient => "TCP client",
            Kind::TcpServer => "TCP server",
            Kind::Udp => "UDP",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Kind::TcpClient => Icon::Upload,
            Kind::TcpServer => Icon::Download,
            Kind::Udp => Icon::Zap,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Selected {
    Checks,
    Tool(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    In,
    Out,
    /// Echo and telnet replies sent without the user.
    Auto,
    Info,
    Error,
}

/// One line of a tool's log.
struct LogLine {
    time: SharedString,
    dir: Direction,
    peer: SharedString,
    data: Vec<u8>,
    /// For Info and Error lines.
    text: SharedString,
}

/// One TCP client, TCP server or UDP socket and its log.
struct Tool {
    id: usize,
    kind: Kind,
    /// Client: the host to connect to. UDP: the host to send to.
    host: Entity<TextField>,
    /// Client: the port to connect to. UDP: the port to send to.
    port: Entity<TextField>,
    /// Server and UDP: the address and port to listen on (empty port: any free port).
    bind_ip: Entity<TextField>,
    bind_port: Entity<TextField>,
    payload: Entity<TextField>,
    repeat_ms: Entity<TextField>,
    options: LinkOptions,
    link: Option<LinkHandle>,
    _events: Option<Task<()>>,
    repeat: Option<Task<()>>,
    running: bool,
    local: Option<SocketAddr>,
    peers: Vec<(ConnId, SocketAddr)>,
    /// Server: the client a send goes to (`None`: all of them).
    target: Option<ConnId>,
    log: Vec<LogLine>,
    scroll: UniformListScrollHandle,
    display: DisplayFormat,
    input: InputFormat,
    escapes: bool,
    ending: LineEnding,
    beep: bool,
    sent: u64,
    received: u64,
    error: Option<SharedString>,
}

pub struct NetworkView {
    services: Rc<Services>,
    focus_handle: FocusHandle,
    selected: Selected,
    tools: Vec<Tool>,
    next_id: usize,
    // Quick checks
    check_host: Entity<TextField>,
    check_ports: Entity<TextField>,
    scan: Option<(ScanHandle, Task<()>)>,
    scan_results: Vec<(u16, bool, Option<Duration>)>,
    scan_total: usize,
    ping_task: Option<Task<()>>,
    ping_lines: Vec<SharedString>,
    lookup_task: Option<Task<()>>,
    lookup_lines: Vec<SharedString>,
    check_error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for NetworkView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// The local time for a log line ("14:02:07.123").
fn now_text() -> SharedString {
    let (h, m, s, ms) = shellf_win::clock::local_time(SystemTime::now()).unwrap_or((0, 0, 0, 0));
    SharedString::from(format!("{h:02}:{m:02}:{s:02}.{ms:03}"))
}

fn human_bytes(n: u64) -> String {
    shellf_sftp::human_size(n)
}

impl NetworkView {
    pub fn new(services: Rc<Services>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let check_host = cx.new(|cx| TextField::new(cx, "Host name or IP address", false, 1));
        let check_ports = cx.new(|cx| {
            let mut f = TextField::new(cx, "Ports: 22, 80, 443, 8000-8010", false, 2);
            f.set_text("22, 80, 443", cx);
            f
        });
        let subscriptions = vec![cx.subscribe_in(
            &check_ports,
            window,
            |this, _, e: &TextFieldEvent, _, cx| {
                if let TextFieldEvent::Submitted = e {
                    this.start_scan(cx);
                }
            },
        )];
        Self {
            services,
            focus_handle: cx.focus_handle(),
            selected: Selected::Checks,
            tools: Vec::new(),
            next_id: 1,
            check_host,
            check_ports,
            scan: None,
            scan_results: Vec::new(),
            scan_total: 0,
            ping_task: None,
            ping_lines: Vec::new(),
            lookup_task: None,
            lookup_lines: Vec::new(),
            check_error: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &gpui::App) {
        let field = match self.selected {
            Selected::Checks => Some(&self.check_host),
            Selected::Tool(id) => self.tools.iter().find(|t| t.id == id).map(|t| &t.payload),
        };
        match field {
            Some(f) => f.read(cx).focus(window),
            None => window.focus(&self.focus_handle),
        }
    }

    fn runtime(&self) -> tokio::runtime::Handle {
        self.services.sessions.borrow().runtime()
    }

    fn tool_mut(&mut self, id: usize) -> Option<&mut Tool> {
        self.tools.iter_mut().find(|t| t.id == id)
    }

    // ----- Tools -----

    fn add_tool(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        let host = cx.new(|cx| {
            let mut f = TextField::new(cx, "Host name or IP address", false, 1);
            if kind == Kind::Udp {
                f.set_text("127.0.0.1", cx);
            }
            f
        });
        let port = cx.new(|cx| TextField::new(cx, "Port", false, 2));
        let bind_ip = cx.new(|cx| {
            let mut f = TextField::new(cx, "Listen on", false, 3);
            f.set_text("0.0.0.0", cx);
            f
        });
        let bind_port = cx.new(|cx| {
            TextField::new(
                cx,
                if kind == Kind::Udp {
                    "Local port (empty: any)"
                } else {
                    "Port"
                },
                false,
                4,
            )
        });
        let payload = cx.new(|cx| {
            TextField::new(
                cx,
                "Payload to send (Enter sends): text, or hex like 48 65 6C 6C 6F",
                false,
                5,
            )
        });
        let repeat_ms = cx.new(|cx| {
            let mut f = TextField::new(cx, "ms", false, 6);
            f.set_text("1000", cx);
            f
        });
        self._subscriptions.push(cx.subscribe_in(
            &payload,
            window,
            move |this, _, e: &TextFieldEvent, _, cx| {
                if let TextFieldEvent::Submitted = e {
                    this.send(id, cx);
                }
            },
        ));
        for field in [&host, &port, &bind_ip, &bind_port] {
            self._subscriptions.push(cx.subscribe_in(
                field,
                window,
                move |this, _, e: &TextFieldEvent, _, cx| {
                    if let TextFieldEvent::Submitted = e
                        && this.tools.iter().any(|t| t.id == id && !t.running)
                    {
                        this.start(id, cx);
                    }
                },
            ));
        }
        self.tools.push(Tool {
            id,
            kind,
            host,
            port,
            bind_ip,
            bind_port,
            payload,
            repeat_ms,
            options: LinkOptions::default(),
            link: None,
            _events: None,
            repeat: None,
            running: false,
            local: None,
            peers: Vec::new(),
            target: None,
            log: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            display: DisplayFormat::Text,
            input: InputFormat::Text,
            escapes: true,
            ending: LineEnding::None,
            beep: false,
            sent: 0,
            received: 0,
            error: None,
        });
        self.selected = Selected::Tool(id);
        if let Some(t) = self.tools.last() {
            let first = if kind == Kind::TcpServer {
                &t.bind_port
            } else {
                &t.host
            };
            first.read(cx).focus(window);
        }
        cx.notify();
    }

    fn remove_tool(&mut self, id: usize, cx: &mut Context<Self>) {
        self.stop(id, cx);
        self.tools.retain(|t| t.id != id);
        if self.selected == Selected::Tool(id) {
            self.selected = self
                .tools
                .last()
                .map_or(Selected::Checks, |t| Selected::Tool(t.id));
        }
        cx.notify();
    }

    fn push_log(tool: &mut Tool, dir: Direction, peer: String, data: Vec<u8>, text: String) {
        if tool.log.len() >= MAX_LOG {
            tool.log.drain(..tool.log.len() + 1 - MAX_LOG);
        }
        tool.log.push(LogLine {
            time: now_text(),
            dir,
            peer: peer.into(),
            data,
            text: text.into(),
        });
        let last = tool.log.len() - 1;
        tool.scroll
            .scroll_to_item(last, gpui::ScrollStrategy::Bottom);
    }

    fn info(tool: &mut Tool, dir: Direction, text: impl Into<String>) {
        Self::push_log(tool, dir, String::new(), Vec::new(), text.into());
    }

    /// Connect, listen or open, with what the fields say.
    fn start(&mut self, id: usize, cx: &mut Context<Self>) {
        let rt = self.runtime();
        let Some(tool) = self.tool_mut(id) else {
            return;
        };
        if tool.running {
            return;
        }
        tool.error = None;
        let options = tool.options.clone();
        let (link, events) = match tool.kind {
            Kind::TcpClient => {
                let host = tool.host.read(cx).text().trim().to_owned();
                let Some(port) = parse_port(tool.port.read(cx).text()) else {
                    tool.error = Some("Type a port from 1 to 65535.".into());
                    cx.notify();
                    return;
                };
                if host.is_empty() {
                    tool.error = Some("Type the host to connect to.".into());
                    cx.notify();
                    return;
                }
                Self::info(
                    tool,
                    Direction::Info,
                    format!("Connecting to {host}:{port}\u{2026}"),
                );
                shellf_net::tcp_connect(&rt, host, port, CONNECT_TIMEOUT, options)
            }
            Kind::TcpServer | Kind::Udp => {
                let ip_text = tool.bind_ip.read(cx).text().trim().to_owned();
                let ip: IpAddr = if ip_text.is_empty() {
                    IpAddr::V4(Ipv4Addr::UNSPECIFIED)
                } else {
                    match ip_text.trim_matches(['[', ']']).parse() {
                        Ok(ip) => ip,
                        Err(_) => {
                            tool.error = Some(
                                "Listen on an IP address of this PC, such as 0.0.0.0 (all) or \
                                 127.0.0.1 (this PC only)."
                                    .into(),
                            );
                            cx.notify();
                            return;
                        }
                    }
                };
                let port_text = tool.bind_port.read(cx).text().trim().to_owned();
                let port = if port_text.is_empty() && tool.kind == Kind::Udp {
                    0
                } else {
                    match parse_port(&port_text) {
                        Some(p) => p,
                        None => {
                            tool.error = Some("Type a port from 1 to 65535.".into());
                            cx.notify();
                            return;
                        }
                    }
                };
                if tool.kind == Kind::TcpServer {
                    shellf_net::tcp_listen(&rt, ip, port, options)
                } else {
                    shellf_net::udp_open(&rt, ip, port, options)
                }
            }
        };
        tool.running = true;
        tool.link = Some(link);
        tool.peers.clear();
        tool.target = None;
        tool.local = None;
        tool._events = Some(cx.spawn(async move |this, cx| {
            let mut events = events;
            while let Some(event) = events.next().await {
                let stop = matches!(event, NetEvent::Stopped);
                if this
                    .update(cx, |this, cx| this.on_event(id, event, cx))
                    .is_err()
                    || stop
                {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn stop(&mut self, id: usize, cx: &mut Context<Self>) {
        if let Some(tool) = self.tool_mut(id) {
            tool.repeat = None;
            if let Some(link) = tool.link.take() {
                link.stop();
            }
        }
        cx.notify();
    }

    fn on_event(&mut self, id: usize, event: NetEvent, cx: &mut Context<Self>) {
        let Some(tool) = self.tool_mut(id) else {
            return;
        };
        match event {
            NetEvent::Connected { conn, peer, local } => {
                tool.peers.push((conn, peer));
                if tool.kind == Kind::TcpClient {
                    tool.local = Some(local);
                }
                Self::info(
                    tool,
                    Direction::Info,
                    format!("{peer} connected (local {local})"),
                );
            }
            NetEvent::Listening { local } => {
                tool.local = Some(local);
                Self::info(tool, Direction::Info, format!("Listening on {local}"));
            }
            NetEvent::Received { peer, data, .. } => {
                tool.received += data.len() as u64;
                if tool.beep {
                    shellf_win::sound::beep();
                }
                Self::push_log(tool, Direction::In, peer.to_string(), data, String::new());
            }
            NetEvent::Sent {
                peer, data, auto, ..
            } => {
                tool.sent += data.len() as u64;
                let dir = if auto {
                    Direction::Auto
                } else {
                    Direction::Out
                };
                Self::push_log(tool, dir, peer.to_string(), data, String::new());
            }
            NetEvent::Closed { conn, peer, reason } => {
                tool.peers.retain(|(c, _)| *c != conn);
                if tool.target == Some(conn) {
                    tool.target = None;
                }
                Self::info(tool, Direction::Info, format!("{peer}: {reason}"));
            }
            NetEvent::Error(text) => {
                Self::info(tool, Direction::Error, text);
            }
            NetEvent::Stopped => {
                tool.running = false;
                tool.link = None;
                tool.repeat = None;
                tool.peers.clear();
                tool.local = None;
                Self::info(tool, Direction::Info, "Stopped");
            }
        }
        cx.notify();
    }

    /// The payload as bytes, or the reason it cannot be sent (shown under the field).
    fn payload_bytes(tool: &Tool, cx: &Context<Self>) -> Result<Vec<u8>, String> {
        encode(
            tool.payload.read(cx).text(),
            tool.input,
            tool.escapes,
            tool.ending,
        )
        .map_err(|e| e.to_string())
    }

    fn send_target(tool: &Tool, cx: &Context<Self>) -> Result<SendTarget, String> {
        match tool.kind {
            Kind::TcpClient => Ok(SendTarget::All),
            Kind::TcpServer => Ok(tool.target.map_or(SendTarget::All, SendTarget::Conn)),
            Kind::Udp => {
                let host = tool.host.read(cx).text().trim().to_owned();
                let port = parse_port(tool.port.read(cx).text());
                match (host.is_empty(), port) {
                    (false, Some(port)) => Ok(SendTarget::To { host, port }),
                    _ => Err("Type the host and port to send to.".to_owned()),
                }
            }
        }
    }

    fn send(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(tool) = self.tools.iter().find(|t| t.id == id) else {
            return;
        };
        let result = Self::payload_bytes(tool, cx)
            .and_then(|data| Self::send_target(tool, cx).map(|target| (data, target)));
        let Some(tool) = self.tool_mut(id) else {
            return;
        };
        match result {
            Ok((data, target)) => {
                tool.error = None;
                match &tool.link {
                    Some(link) if tool.running => link.send(target, data),
                    _ => tool.error = Some("Start it first.".into()),
                }
            }
            Err(e) => tool.error = Some(e.into()),
        }
        cx.notify();
    }

    /// Sends the payload again every so many milliseconds until stopped.
    fn toggle_repeat(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(tool) = self.tools.iter().find(|t| t.id == id) else {
            return;
        };
        if tool.repeat.is_some() {
            if let Some(tool) = self.tool_mut(id) {
                tool.repeat = None;
            }
            cx.notify();
            return;
        }
        let ms = tool
            .repeat_ms
            .read(cx)
            .text()
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|ms| *ms >= MIN_REPEAT_MS);
        let Some(ms) = ms else {
            if let Some(tool) = self.tool_mut(id) {
                tool.error = Some(format!("Repeat every {MIN_REPEAT_MS} ms or more.").into());
            }
            cx.notify();
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            loop {
                let ok = this
                    .update(cx, |this, cx| {
                        this.send(id, cx);
                        this.tools
                            .iter()
                            .any(|t| t.id == id && t.running && t.error.is_none())
                    })
                    .unwrap_or(false);
                if !ok {
                    let _ = this.update(cx, |this, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.repeat = None;
                        }
                        cx.notify();
                    });
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
            }
        });
        if let Some(tool) = self.tool_mut(id) {
            tool.repeat = Some(task);
        }
        cx.notify();
    }

    // ----- Quick checks -----

    fn check_host(&self, cx: &Context<Self>) -> Option<String> {
        let host = self.check_host.read(cx).text().trim().to_owned();
        (!host.is_empty()).then_some(host)
    }

    fn start_scan(&mut self, cx: &mut Context<Self>) {
        self.check_error = None;
        let Some(host) = self.check_host(cx) else {
            self.check_error = Some("Type a host first.".into());
            cx.notify();
            return;
        };
        let ports = match parse_ports(self.check_ports.read(cx).text()) {
            Ok(p) => p,
            Err(e) => {
                self.check_error = Some(e.to_string().into());
                cx.notify();
                return;
            }
        };
        self.scan_total = ports.len();
        self.scan_results.clear();
        let (handle, mut events) =
            shellf_net::port_check(&self.runtime(), host, ports, PORT_TIMEOUT);
        let task = cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                let done = matches!(event, ScanEvent::Done);
                let _ = this.update(cx, |this, cx| {
                    match event {
                        ScanEvent::Port { port, open, time } => {
                            this.scan_results.push((port, open, time));
                            this.scan_results.sort_by_key(|r| r.0);
                        }
                        ScanEvent::Error(e) => this.check_error = Some(e.into()),
                        ScanEvent::Done => {}
                    }
                    cx.notify();
                });
                if done {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.scan = None;
                cx.notify();
            });
        });
        self.scan = Some((handle, task));
        cx.notify();
    }

    fn start_ping(&mut self, cx: &mut Context<Self>) {
        self.check_error = None;
        let Some(host) = self.check_host(cx) else {
            self.check_error = Some("Type a host first.".into());
            cx.notify();
            return;
        };
        self.ping_lines.clear();
        let rt = self.runtime();
        self.ping_task = Some(cx.spawn(async move |this, cx| {
            let lookup = rt.spawn(shellf_net::lookup(host));
            let addr = match lookup.await {
                Ok(Ok(addrs)) if !addrs.is_empty() => addrs[0],
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.ping_lines.push(e.into());
                        this.ping_task = None;
                        cx.notify();
                    });
                    return;
                }
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.ping_lines.push("The name was not found.".into());
                        this.ping_task = None;
                        cx.notify();
                    });
                    return;
                }
            };
            let mut answered = 0;
            for i in 0..PINGS {
                let reply = cx
                    .background_executor()
                    .spawn(async move { shellf_win::ping::ping(addr, Duration::from_secs(2)) })
                    .await;
                let line = match reply {
                    Ok(Some(time)) => {
                        answered += 1;
                        format!("Reply from {addr}: {} ms", time.as_millis())
                    }
                    Ok(None) => format!("No reply from {addr}"),
                    Err(_) => "Ping is not available on this PC.".to_owned(),
                };
                let stop = this
                    .update(cx, |this, cx| {
                        this.ping_lines.push(line.into());
                        cx.notify();
                    })
                    .is_err();
                if stop {
                    return;
                }
                if i + 1 < PINGS {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.ping_lines
                    .push(format!("{answered} of {PINGS} answered").into());
                this.ping_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn start_lookup(&mut self, cx: &mut Context<Self>) {
        self.check_error = None;
        let Some(host) = self.check_host(cx) else {
            self.check_error = Some("Type a host first.".into());
            cx.notify();
            return;
        };
        self.lookup_lines.clear();
        let task = self.runtime().spawn(shellf_net::lookup(host));
        self.lookup_task = Some(cx.spawn(async move |this, cx| {
            let lines: Vec<SharedString> = match task.await {
                Ok(Ok(addrs)) if !addrs.is_empty() => {
                    addrs.iter().map(|a| a.to_string().into()).collect()
                }
                Ok(Err(e)) => vec![e.into()],
                _ => vec!["No addresses found.".into()],
            };
            let _ = this.update(cx, |this, cx| {
                this.lookup_lines = lines;
                this.lookup_task = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    // ----- Rendering -----

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |id: gpui::ElementId,
                    which: Icon,
                    label: String,
                    detail: Option<String>,
                    selected: bool,
                    running: Option<bool>| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(theme::space::MD))
                .min_h(px(theme::height::ROW + 8.))
                .px(px(theme::space::MD))
                .py(px(theme::space::XS))
                .rounded(px(theme::radius::MD))
                .cursor_pointer()
                .map(|d| {
                    if selected {
                        d.bg(theme::accent_soft()).text_color(theme::text())
                    } else {
                        d.text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                    }
                })
                .child(icon(
                    which,
                    px(theme::height::ICON),
                    if selected {
                        theme::accent()
                    } else {
                        theme::text_muted()
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(truncated(label).text_size(px(theme::text::MD)))
                        .when_some(detail, |d, detail| {
                            d.child(
                                truncated(detail)
                                    .text_size(px(theme::text::XS))
                                    .text_color(theme::text_muted()),
                            )
                        }),
                )
                .when_some(running, |d, on| {
                    d.child(div().flex_none().size(px(8.)).rounded_full().bg(if on {
                        theme::success()
                    } else {
                        theme::text_disabled()
                    }))
                })
        };
        let mut list = div().flex().flex_col().gap(px(2.)).child(
            item(
                "net-checks".into(),
                Icon::Activity,
                "Quick checks".into(),
                Some("Ports, ping, name lookup".into()),
                self.selected == Selected::Checks,
                None,
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.selected = Selected::Checks;
                cx.notify();
            })),
        );
        for tool in &self.tools {
            let id = tool.id;
            let detail = match (tool.kind, tool.local, tool.running) {
                (Kind::TcpServer, Some(local), true) => Some(format!(
                    "port {} \u{b7} {} clients",
                    local.port(),
                    tool.peers.len()
                )),
                (Kind::Udp, Some(local), true) => Some(format!("port {}", local.port())),
                (Kind::TcpClient, _, true) => Some(format!(
                    "{}:{}",
                    tool.host.read(cx).text().trim(),
                    tool.port.read(cx).text().trim()
                )),
                _ => Some("stopped".into()),
            };
            list = list.child(
                item(
                    ("net-tool", id).into(),
                    tool.kind.icon(),
                    format!("{} {id}", tool.kind.label()),
                    detail,
                    self.selected == Selected::Tool(id),
                    Some(tool.running),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.selected = Selected::Tool(id);
                    cx.notify();
                }))
                .on_mouse_down(
                    gpui::MouseButton::Middle,
                    cx.listener(move |this, _: &gpui::MouseDownEvent, _, cx| {
                        this.remove_tool(id, cx)
                    }),
                ),
            );
        }
        let add = |id: &'static str, kind: Kind, cx: &mut Context<Self>| {
            button(
                id,
                format!("+ {}", kind.label()),
                ButtonKind::Normal,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.add_tool(kind, window, cx)
                }),
            )
        };
        div()
            .id("net-rail")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(230.))
            .h_full()
            .gap(px(theme::space::LG))
            .p(px(theme::space::MD))
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border_subtle())
            .overflow_y_scroll()
            .child(section_label("Network"))
            .child(list)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(theme::space::SM))
                    .child(add("net-add-client", Kind::TcpClient, cx))
                    .child(add("net-add-server", Kind::TcpServer, cx))
                    .child(add("net-add-udp", Kind::Udp, cx)),
            )
    }

    fn render_checks(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let busy_scan = self.scan.is_some();
        let open = self.scan_results.iter().filter(|r| r.1).count();
        let mut results = div().flex().flex_wrap().gap(px(theme::space::SM));
        for &(port, is_open, time) in &self.scan_results {
            let text = match (is_open, time) {
                (true, Some(t)) => format!("{port} open \u{b7} {} ms", t.as_millis()),
                (true, None) => format!("{port} open"),
                (false, _) => format!("{port} closed"),
            };
            results = results.child(
                div()
                    .px(px(theme::space::MD))
                    .py(px(2.))
                    .rounded(px(theme::radius::MD))
                    .border_1()
                    .text_size(px(theme::text::SM))
                    .map(|d| {
                        if is_open {
                            d.border_color(theme::success())
                                .text_color(theme::success())
                        } else {
                            d.border_color(theme::border())
                                .text_color(theme::text_muted())
                        }
                    })
                    .child(text),
            );
        }
        let lines = |lines: &[SharedString]| {
            let mut col = div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .font_family(super::terminal_font::FAMILY)
                .text_size(px(theme::text::SM));
            for l in lines {
                col = col.child(l.clone());
            }
            col
        };
        div()
            .id("net-checks-panel")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .gap(px(theme::space::LG))
            .p(px(theme::space::XL))
            .overflow_y_scroll()
            .child(subheading("Quick checks"))
            .child(paragraph(
                "Is a port open, does the host answer, what does a name point to. Nothing is \
                 saved.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(theme::space::MD))
                    .child(div().w(px(280.)).child(self.check_host.clone()))
                    .child(div().w(px(260.)).child(self.check_ports.clone())),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(theme::space::MD))
                    .child(button(
                        "net-scan",
                        if busy_scan {
                            "Stop check"
                        } else {
                            "Check ports"
                        },
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            if this.scan.take().is_none() {
                                this.start_scan(cx);
                            }
                            cx.notify();
                        }),
                    ))
                    .child(button(
                        "net-ping",
                        if self.ping_task.is_some() {
                            "Pinging\u{2026}"
                        } else {
                            "Ping"
                        },
                        ButtonKind::Normal,
                        self.ping_task.is_none(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.start_ping(cx)),
                    ))
                    .child(button(
                        "net-lookup",
                        "Look up name",
                        ButtonKind::Normal,
                        self.lookup_task.is_none(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.start_lookup(cx)),
                    )),
            )
            .when_some(self.check_error.clone(), |d, e| d.child(error_text(e)))
            .when(self.scan_total > 0, |d| {
                d.child(section_label(format!(
                    "Ports: {open} open of {} checked{}",
                    self.scan_results.len(),
                    if busy_scan {
                        format!(" ({} to go)", self.scan_total - self.scan_results.len())
                    } else {
                        String::new()
                    }
                )))
                .child(results)
            })
            .when(!self.ping_lines.is_empty(), |d| {
                d.child(section_label("Ping"))
                    .child(lines(&self.ping_lines))
            })
            .when(!self.lookup_lines.is_empty(), |d| {
                d.child(section_label("Addresses"))
                    .child(lines(&self.lookup_lines))
            })
    }

    fn render_tool(&self, id: usize, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let tool = self.tools.iter().find(|t| t.id == id)?;
        let kind = tool.kind;
        let running = tool.running;
        let field = |label: &'static str, f: &Entity<TextField>, w: f32| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .w(px(w))
                .child(
                    div()
                        .text_size(px(theme::text::SM))
                        .text_color(theme::text_muted())
                        .child(label),
                )
                .child(f.clone())
        };
        let mut config = div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap(px(theme::space::MD));
        match kind {
            Kind::TcpClient => {
                config = config
                    .child(field("Host", &tool.host, 260.))
                    .child(field("Port", &tool.port, 90.));
            }
            Kind::TcpServer => {
                config = config
                    .child(field("Listen on", &tool.bind_ip, 160.))
                    .child(field("Port", &tool.bind_port, 90.));
            }
            Kind::Udp => {
                config = config
                    .child(field("Listen on", &tool.bind_ip, 140.))
                    .child(field("Local port", &tool.bind_port, 110.))
                    .child(field("Send to host", &tool.host, 220.))
                    .child(field("Port", &tool.port, 90.));
            }
        }
        let start_label = match (kind, running) {
            (_, true) => match kind {
                Kind::TcpClient => "Disconnect",
                Kind::TcpServer => "Stop listening",
                Kind::Udp => "Close",
            },
            (Kind::TcpClient, false) => "Connect",
            (Kind::TcpServer, false) => "Start listening",
            (Kind::Udp, false) => "Open",
        };
        config = config.child(button(
            ("net-start", id),
            start_label,
            if running {
                ButtonKind::Normal
            } else {
                ButtonKind::Primary
            },
            true,
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                let on = this.tools.iter().any(|t| t.id == id && t.running);
                if on {
                    this.stop(id, cx);
                } else {
                    this.start(id, cx);
                }
            }),
        ));
        let mut options = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(theme::space::LG));
        if kind != Kind::TcpClient {
            options = options.child(checkbox(
                ("net-echo", id),
                tool.options.echo,
                "Echo back what arrives",
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(t) = this.tool_mut(id) {
                        t.options.echo = !t.options.echo;
                        if let Some(link) = &t.link {
                            link.set_options(t.options.clone());
                        }
                    }
                    cx.notify();
                }),
            ));
        }
        if kind != Kind::Udp {
            options = options.child(
                checkbox(
                    ("net-telnet", id),
                    tool.options.telnet,
                    "Telnet mode",
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.options.telnet = !t.options.telnet;
                            if let Some(link) = &t.link {
                                link.set_options(t.options.clone());
                            }
                        }
                        cx.notify();
                    }),
                )
                .tooltip(tooltip(
                    "Answers the telnet option questions and hides them from the log",
                )),
            );
        }
        options = options.child(checkbox(
            ("net-beep", id),
            tool.beep,
            "Sound when data arrives",
            cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(t) = this.tool_mut(id) {
                    t.beep = !t.beep;
                }
                cx.notify();
            }),
        ));
        let status = match (kind, tool.local, running) {
            (Kind::TcpClient, Some(local), true) => match tool.peers.first() {
                Some((_, peer)) => format!("Connected to {peer} from {local}"),
                None => "Connecting\u{2026}".to_owned(),
            },
            (Kind::TcpClient, None, true) => "Connecting\u{2026}".to_owned(),
            (Kind::TcpServer, Some(local), true) => {
                format!("Listening on {local} \u{b7} {} clients", tool.peers.len())
            }
            (Kind::Udp, Some(local), true) => format!("Open on {local}"),
            (_, _, true) => "Starting\u{2026}".to_owned(),
            _ => "Not running".to_owned(),
        };
        // Server: who a send goes to; × drops a client.
        let clients = (kind == Kind::TcpServer && !tool.peers.is_empty()).then(|| {
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(theme::space::SM))
                .child(chip(
                    ("net-target-all", id),
                    "All clients",
                    tool.target.is_none(),
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.target = None;
                        }
                        cx.notify();
                    }),
                ));
            for &(conn, peer) in &tool.peers {
                row = row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(chip(
                            ("net-target", id * 100_000 + conn as usize),
                            peer.to_string(),
                            tool.target == Some(conn),
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(t) = this.tool_mut(id) {
                                    t.target = Some(conn);
                                }
                                cx.notify();
                            }),
                        ))
                        .child(
                            icon_button(
                                ("net-kick", id * 100_000 + conn as usize),
                                Icon::Close,
                                false,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    if let Some(link) =
                                        this.tool_mut(id).and_then(|t| t.link.clone())
                                    {
                                        link.disconnect(conn);
                                    }
                                    cx.notify();
                                }),
                            )
                            .tooltip(tooltip("Disconnect this client")),
                        ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(theme::space::XS))
                .child(section_label("Send to"))
                .child(row)
        });
        let display_chips = {
            let mut row = div().flex().gap(px(4.));
            for (i, (format, label)) in [
                (DisplayFormat::Text, "Text"),
                (DisplayFormat::Hex, "Hex"),
                (DisplayFormat::Binary, "Binary"),
            ]
            .into_iter()
            .enumerate()
            {
                row = row.child(chip(
                    ("net-display", id * 10 + i),
                    label,
                    tool.display == format,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.display = format;
                        }
                        cx.notify();
                    }),
                ));
            }
            row
        };
        let log_bar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(theme::space::MD))
            .child(section_label("Show as"))
            .child(display_chips)
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(format!(
                        "Sent {} \u{b7} Received {}",
                        human_bytes(tool.sent),
                        human_bytes(tool.received)
                    )),
            )
            .child(button(
                ("net-clear", id),
                "Clear",
                ButtonKind::Ghost,
                !tool.log.is_empty(),
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(t) = this.tool_mut(id) {
                        t.log.clear();
                        t.sent = 0;
                        t.received = 0;
                    }
                    cx.notify();
                }),
            ));
        let count = tool.log.len();
        let log = div()
            .flex_1()
            .min_h(px(160.))
            .rounded(px(theme::radius::MD))
            .border_1()
            .border_color(theme::border())
            .bg(theme::field_bg())
            .p(px(theme::space::XS))
            .child(if count == 0 {
                div()
                    .p(px(theme::space::MD))
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child("Nothing yet. What is sent and received shows here.")
                    .into_any_element()
            } else {
                uniform_list(
                    ("net-log", id),
                    count,
                    cx.processor(move |this, range, _window, _cx| this.render_log_rows(id, range)),
                )
                .track_scroll(tool.scroll.clone())
                .size_full()
                .into_any_element()
            });
        let input_chips = {
            let mut row = div().flex().flex_wrap().items_center().gap(px(4.));
            for (i, (format, label)) in [(InputFormat::Text, "Text"), (InputFormat::Hex, "Hex")]
                .into_iter()
                .enumerate()
            {
                row = row.child(chip(
                    ("net-input", id * 10 + i),
                    label,
                    tool.input == format,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.input = format;
                        }
                        cx.notify();
                    }),
                ));
            }
            row = row.child(div().w(px(theme::space::MD)));
            for (i, (ending, label)) in [
                (LineEnding::None, "No line end"),
                (LineEnding::Cr, "CR"),
                (LineEnding::Lf, "LF"),
                (LineEnding::CrLf, "CR LF"),
            ]
            .into_iter()
            .enumerate()
            {
                row = row.child(chip(
                    ("net-ending", id * 10 + i),
                    label,
                    tool.ending == ending,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.ending = ending;
                        }
                        cx.notify();
                    }),
                ));
            }
            row.child(
                checkbox(
                    ("net-escapes", id),
                    tool.escapes,
                    "\\r \\n \\t \\xHH",
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(t) = this.tool_mut(id) {
                            t.escapes = !t.escapes;
                        }
                        cx.notify();
                    }),
                )
                .tooltip(tooltip(
                    "In text, \\r \\n \\t \\0 \\\\ and \\xHH become those bytes",
                )),
            )
        };
        let repeating = tool.repeat.is_some();
        let send_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(theme::space::MD))
            .child(div().flex_1().min_w(px(240.)).child(tool.payload.clone()))
            .child(button(
                ("net-send", id),
                "Send",
                ButtonKind::Primary,
                running,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.send(id, cx)),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::space::SM))
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child("every"),
                    )
                    .child(div().w(px(70.)).child(tool.repeat_ms.clone()))
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child("ms"),
                    )
                    .child(button(
                        ("net-repeat", id),
                        if repeating { "Stop repeat" } else { "Repeat" },
                        ButtonKind::Normal,
                        running || repeating,
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_repeat(id, cx)),
                    )),
            );
        Some(
            div()
                .id(("net-tool-panel", id))
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .gap(px(theme::space::MD))
                .p(px(theme::space::XL))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(theme::space::MD))
                        .child(icon(kind.icon(), px(18.), theme::accent()))
                        .child(
                            div()
                                .text_size(px(theme::text::LG))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(format!("{} {id}", kind.label())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .size(px(8.))
                                .rounded_full()
                                .bg(if running {
                                    theme::success()
                                } else {
                                    theme::text_disabled()
                                }),
                        )
                        .child(
                            truncated(status)
                                .flex_1()
                                .text_size(px(theme::text::SM))
                                .text_color(theme::text_muted()),
                        )
                        .child(
                            button(
                                ("net-remove", id),
                                "Remove",
                                ButtonKind::Ghost,
                                true,
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.remove_tool(id, cx)
                                }),
                            )
                            .tooltip(tooltip("Stop it and remove it from the list")),
                        ),
                )
                .child(config)
                .child(options)
                .children(clients)
                .child(log_bar)
                .child(log)
                .child(input_chips)
                .child(send_row)
                .when_some(tool.error.clone(), |d, e| d.child(error_text(e)))
                .into_any_element(),
        )
    }

    fn render_log_rows(&self, id: usize, range: std::ops::Range<usize>) -> Vec<gpui::AnyElement> {
        let Some(tool) = self.tools.iter().find(|t| t.id == id) else {
            return Vec::new();
        };
        range
            .filter_map(|i| tool.log.get(i))
            .map(|line| {
                let (arrow, color) = match line.dir {
                    Direction::In => ("\u{2190}", theme::success()),
                    Direction::Out => ("\u{2192}", theme::accent()),
                    Direction::Auto => ("\u{21b2}", theme::text_muted()),
                    Direction::Info => ("\u{2022}", theme::text_muted()),
                    Direction::Error => ("!", theme::error()),
                };
                let body: SharedString = match line.dir {
                    Direction::Info | Direction::Error => line.text.clone(),
                    _ => render(&line.data, tool.display).into(),
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(theme::space::MD))
                    .h(px(LOG_ROW))
                    .px(px(theme::space::SM))
                    .font_family(super::terminal_font::FAMILY)
                    .text_size(px(theme::text::SM))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::text_disabled())
                            .child(line.time.clone()),
                    )
                    .child(div().flex_none().w(px(12.)).text_color(color).child(arrow))
                    .when(!line.peer.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(theme::text_muted())
                                .child(line.peer.clone()),
                        )
                    })
                    .child(
                        truncated(body)
                            .flex_1()
                            .text_color(if line.dir == Direction::Error {
                                theme::error()
                            } else {
                                theme::text()
                            }),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for NetworkView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = match self.selected {
            Selected::Checks => self.render_checks(cx).into_any_element(),
            Selected::Tool(id) => self
                .render_tool(id, cx)
                .unwrap_or_else(|| self.render_checks(cx).into_any_element()),
        };
        div()
            .id("network-view")
            .track_focus(&self.focus_handle)
            .flex()
            .size_full()
            .bg(theme::bg())
            .text_color(theme::text())
            .text_size(px(theme::text::MD))
            .child(self.render_rail(cx))
            .child(main)
    }
}
