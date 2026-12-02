//! `shellf-net`: the network playground (a TCP and UDP test tool like Packet Sender or
//! Hercules). Pure parts ([`payload`], [`ports`], [`telnet`]) plus the running sockets
//! ([`link`]) and the port check and name lookup ([`scan`]) on the tokio runtime.
//!
//! Traffic only goes where the user points it (hard rule 4). Hosts, addresses and payloads
//! never reach a log line; error texts are plain words without them.

pub mod link;
pub mod payload;
pub mod ports;
mod resolve;
pub mod scan;
pub mod telnet;

pub use link::{
    ConnId, LinkHandle, LinkOptions, MAX_CLIENTS, NetEvent, SendTarget, tcp_connect, tcp_listen,
    udp_open,
};
pub use payload::{DisplayFormat, InputFormat, LineEnding, PayloadError, encode, render};
pub use ports::{MAX_PORTS, PortsError, parse_port, parse_ports};
pub use scan::{ScanEvent, ScanHandle, lookup, port_check};
pub use telnet::TelnetFilter;

/// Bytes asked for in one read from a socket.
pub const READ_BUFFER: usize = 64 * 1024;
