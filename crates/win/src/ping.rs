//! ICMP echo ("ping") through the Windows IP Helper API (spec F14). `IcmpSendEcho` and
//! `Icmp6SendEcho2` need no administrator rights, unlike raw sockets.
//!
//! Only the status checker calls this, and only for machines whose checks the user turned
//! on (hard rule 4). The calls block for up to the timeout: run them on a blocking thread.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::{
    ICMP_ECHO_REPLY, ICMPV6_ECHO_REPLY_LH, Icmp6CreateFile, Icmp6SendEcho2, IcmpCloseHandle,
    IcmpCreateFile, IcmpSendEcho,
};
use windows::Win32::Networking::WinSock::{AF_INET6, IN6_ADDR, IN6_ADDR_0, SOCKADDR_IN6};

use crate::WinError;

/// `IP_SUCCESS`: the echo reply arrived.
const IP_SUCCESS: u32 = 0;
/// The bytes sent in each echo request.
const PAYLOAD: [u8; 32] = *b"shellf status check abcdefghijkl";
/// Room for one reply plus its echoed data, the ICMP error header and the 8 bytes the API
/// asks for on top.
const REPLY_BUFFER: usize = 256;

/// An ICMP handle, closed on drop.
struct IcmpHandle(HANDLE);

impl Drop for IcmpHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from IcmpCreateFile/Icmp6CreateFile and is closed once.
        let _ = unsafe { IcmpCloseHandle(self.0) };
    }
}

/// Sends one echo request to `addr` and waits up to `timeout` for the reply.
/// `Ok(Some(time))`: the host answered after `time`. `Ok(None)`: no answer in time (or the
/// network said it is unreachable). `Err`: the ICMP service could not be opened.
pub fn ping(addr: IpAddr, timeout: Duration) -> Result<Option<Duration>, WinError> {
    let timeout_ms = u32::try_from(timeout.as_millis())
        .unwrap_or(u32::MAX)
        .max(1);
    match addr {
        IpAddr::V4(v4) => ping_v4(v4, timeout_ms),
        IpAddr::V6(v6) => ping_v6(v6, timeout_ms),
    }
}

fn ping_v4(addr: Ipv4Addr, timeout_ms: u32) -> Result<Option<Duration>, WinError> {
    // SAFETY: IcmpCreateFile has no preconditions; failure is reported as an error.
    let handle = unsafe { IcmpCreateFile() }.map_err(|source| WinError {
        context: "open the ICMP service",
        source,
    })?;
    let handle = IcmpHandle(handle);
    // The API wants the address in network byte order, as it sits in memory.
    let destination = u32::from_ne_bytes(addr.octets());
    let mut reply = [0u8; REPLY_BUFFER];
    // SAFETY: the payload and reply buffers are valid for the sizes passed and live until
    // the call returns (it is synchronous); `handle` is an open ICMP handle.
    let count = unsafe {
        IcmpSendEcho(
            handle.0,
            destination,
            PAYLOAD.as_ptr().cast(),
            PAYLOAD.len() as u16,
            None,
            reply.as_mut_ptr().cast(),
            REPLY_BUFFER as u32,
            timeout_ms,
        )
    };
    if count == 0 {
        return Ok(None);
    }
    // SAFETY: on success the buffer starts with an ICMP_ECHO_REPLY; `read_unaligned`
    // copes with the byte array's alignment, and the buffer is larger than the struct.
    let first = unsafe { std::ptr::read_unaligned(reply.as_ptr().cast::<ICMP_ECHO_REPLY>()) };
    Ok((first.Status == IP_SUCCESS).then(|| Duration::from_millis(first.RoundTripTime.into())))
}

fn ping_v6(addr: Ipv6Addr, timeout_ms: u32) -> Result<Option<Duration>, WinError> {
    // SAFETY: Icmp6CreateFile has no preconditions; failure is reported as an error.
    let handle = unsafe { Icmp6CreateFile() }.map_err(|source| WinError {
        context: "open the ICMPv6 service",
        source,
    })?;
    let handle = IcmpHandle(handle);
    let source = SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        ..Default::default()
    };
    let destination = SOCKADDR_IN6 {
        sin6_family: AF_INET6,
        sin6_addr: IN6_ADDR {
            u: IN6_ADDR_0 {
                Byte: addr.octets(),
            },
        },
        ..Default::default()
    };
    let mut reply = [0u8; REPLY_BUFFER];
    // SAFETY: no event and no APC routine, so the call is synchronous; both addresses, the
    // payload and the reply buffer are valid for the sizes passed until it returns.
    let count = unsafe {
        Icmp6SendEcho2(
            handle.0,
            None,
            None,
            None,
            &source,
            &destination,
            PAYLOAD.as_ptr().cast(),
            PAYLOAD.len() as u16,
            None,
            reply.as_mut_ptr().cast(),
            REPLY_BUFFER as u32,
            timeout_ms,
        )
    };
    if count == 0 {
        return Ok(None);
    }
    // SAFETY: on success the buffer starts with an ICMPV6_ECHO_REPLY; `read_unaligned`
    // copes with the byte array's alignment, and the buffer is larger than the struct.
    let first = unsafe { std::ptr::read_unaligned(reply.as_ptr().cast::<ICMPV6_ECHO_REPLY_LH>()) };
    Ok((first.Status == IP_SUCCESS).then(|| Duration::from_millis(first.RoundTripTime.into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_answers() {
        let time = ping(IpAddr::V4(Ipv4Addr::LOCALHOST), Duration::from_secs(2))
            .expect("ICMP service opens");
        assert!(time.is_some());
    }
}
