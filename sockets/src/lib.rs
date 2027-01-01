//! Listening sockets of one address family each. An IPv6 socket made the usual way also takes
//! IPv4 on its port (clients then appear at IPv4-mapped addresses, and whether it does follows
//! the machine's `bindv6only`), so `[::]` and `0.0.0.0` could not hold the same port. These
//! take IPv6 alone (`IPV6_V6ONLY`), which leaves the port's IPv4 side to a socket of its own
//! and gives every client the address it has.

use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use tokio::net::{TcpListener, TcpSocket, UdpSocket};

/// Connections waiting to be accepted, past which the kernel refuses more (it clamps this to
/// `net.core.somaxconn`).
const TCP_BACKLOG: u32 = 1024;

/// Every interface, over IPv4 and over IPv6: where a server listens when its settings name no
/// address.
pub const EVERY_INTERFACE: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::UNSPECIFIED),
    IpAddr::V6(Ipv6Addr::UNSPECIFIED),
];

/// Whether binding failed because this machine has no address of the family: IPv6 turned off
/// or not built into the kernel, say. Any other failure (the port taken, no permission) is a
/// fault whatever asked for the address.
pub fn family_missing(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::AddrNotAvailable
        || error.raw_os_error() == Some(libc::EAFNOSUPPORT)
}

pub fn tcp_listener(addr: SocketAddr) -> io::Result<TcpListener> {
    let socket = if addr.is_ipv6() {
        let socket = TcpSocket::new_v6()?;
        SockRef::from(&socket).set_only_v6(true)?;
        socket
    } else {
        TcpSocket::new_v4()?
    };
    // A restarted server binds its port while connections of the one before linger.
    socket.set_reuseaddr(true)?;
    socket.bind(addr)?;
    socket.listen(TCP_BACKLOG)
}

/// A listener on each of `addrs`. When they are `required` (the settings named them), every one
/// must bind. Otherwise they are the defaults, and one whose family this machine lacks is left
/// out with a log line, so a machine with one family listens on that one. Fails when an address
/// cannot be bound for any other reason, or none is left.
pub fn tcp_listeners(addrs: &[SocketAddr], required: bool) -> io::Result<Vec<TcpListener>> {
    let mut listeners = Vec::new();
    for &addr in addrs {
        match tcp_listener(addr) {
            Ok(listener) => listeners.push(listener),
            Err(e) if !required && family_missing(&e) => {
                tracing::info!("not listening on {addr}: {e}");
            }
            Err(e) => {
                return Err(io::Error::new(
                    e.kind(),
                    format!("could not listen on {addr}: {e}"),
                ));
            }
        }
    }
    if listeners.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::AddrNotAvailable,
            "this machine has no address to listen on over IPv4 or IPv6",
        ));
    }
    Ok(listeners)
}

pub fn udp_socket(addr: SocketAddr) -> io::Result<UdpSocket> {
    UdpSocket::from_std(std_udp_socket(addr, None)?)
}

/// A UDP socket of `addr`'s family alone, not blocking, for a thread that polls its sockets
/// rather than a runtime. `buffer` asks for receive and send buffers of that many bytes each,
/// which the kernel caps at `net.core.rmem_max` and `wmem_max`; `buffer_sizes` says what it gave.
pub fn std_udp_socket(addr: SocketAddr, buffer: Option<usize>) -> io::Result<std::net::UdpSocket> {
    let socket = Socket::new(Domain::for_address(addr), Type::DGRAM, Some(Protocol::UDP))?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    if let Some(bytes) = buffer {
        socket.set_recv_buffer_size(bytes)?;
        socket.set_send_buffer_size(bytes)?;
    }
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    Ok(socket.into())
}

/// A TCP listener of `addr`'s family alone, not blocking, for a thread that polls its sockets.
pub fn std_tcp_listener(addr: SocketAddr) -> io::Result<std::net::TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(TCP_BACKLOG as i32)?;
    Ok(socket.into())
}

/// The receive and send buffer sizes the kernel gave `socket`, in bytes.
pub fn buffer_sizes(socket: &std::net::UdpSocket) -> io::Result<(usize, usize)> {
    let socket = SockRef::from(socket);
    Ok((socket.recv_buffer_size()?, socket.send_buffer_size()?))
}

/// How long a listener whose accept failed is left before it is tried again. A listener out of
/// file descriptors or memory stays ready to accept, and accepting again at once fails again at
/// once; waiting lets connections close first, doubling from `MIN` to `MAX` while it keeps
/// failing.
#[derive(Debug)]
pub struct AcceptBackoff {
    next: std::time::Duration,
    until: Option<std::time::Instant>,
}

impl AcceptBackoff {
    pub const MIN: std::time::Duration = std::time::Duration::from_millis(10);
    pub const MAX: std::time::Duration = std::time::Duration::from_secs(1);

    pub const fn new() -> Self {
        Self {
            next: Self::MIN,
            until: None,
        }
    }

    /// An accept succeeded: the next failure waits `MIN` again.
    pub fn accepted(&mut self) {
        self.next = Self::MIN;
        self.until = None;
    }

    /// An accept failed at `now`: gives how long to leave the listener, which `paused_until`
    /// also says until then.
    pub fn failed(&mut self, now: std::time::Instant) -> std::time::Duration {
        let wait = self.next;
        self.next = (self.next * 2).min(Self::MAX);
        self.until = Some(now + wait);
        wait
    }

    /// When the listener may be tried again, while that is after `now`.
    pub fn paused_until(&self, now: std::time::Instant) -> Option<std::time::Instant> {
        self.until.filter(|until| *until > now)
    }
}

impl Default for AcceptBackoff {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failing_accept_waits_longer_each_time_up_to_the_most_and_starts_over_once_one_succeeds() {
        let start = std::time::Instant::now();
        let mut backoff = AcceptBackoff::new();
        assert_eq!(backoff.paused_until(start), None);
        assert_eq!(backoff.failed(start), AcceptBackoff::MIN);
        assert_eq!(
            backoff.paused_until(start),
            Some(start + AcceptBackoff::MIN)
        );
        assert_eq!(backoff.paused_until(start + AcceptBackoff::MIN), None);
        let mut waits = Vec::new();
        for _ in 0..10 {
            waits.push(backoff.failed(start).as_millis());
        }
        assert_eq!(waits, [20, 40, 80, 160, 320, 640, 1000, 1000, 1000, 1000]);
        backoff.accepted();
        assert_eq!(backoff.paused_until(start), None);
        assert_eq!(backoff.failed(start), AcceptBackoff::MIN);
    }

    /// Both families hold one port at once, which is what listening on `0.0.0.0` and `::`
    /// together needs. Skipped on a machine without IPv6.
    #[tokio::test]
    async fn both_families_share_a_port() {
        let Ok(v6) = tcp_listener((Ipv6Addr::UNSPECIFIED, 0).into()) else {
            return;
        };
        let port = v6.local_addr().expect("address").port();
        tcp_listener((Ipv4Addr::UNSPECIFIED, port).into()).expect("the IPv4 side of the port");

        let v6 = udp_socket((Ipv6Addr::UNSPECIFIED, 0).into()).expect("IPv6 UDP");
        let port = v6.local_addr().expect("address").port();
        udp_socket((Ipv4Addr::UNSPECIFIED, port).into()).expect("the IPv4 side of the port");
    }
}
