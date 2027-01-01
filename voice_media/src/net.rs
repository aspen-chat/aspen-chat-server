//! A media thread's sockets: on each media address, one UDP socket and one TCP listener on the
//! thread's port, and the TCP streams accepted from clients UDP cannot reach. A stream carries
//! ICE, DTLS, and SRTP framed as RFC 4571 says, each packet led by its length in two bytes.

use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::time::Instant;
use str0m::Candidate;
use str0m::net::TcpType;

/// The receive and send buffers each UDP socket asks for. Every connection on the thread shares
/// the socket, so a burst (a thousand DTLS handshakes at once) or a moment the thread falls
/// behind must fit; the kernel caps it at `net.core.rmem_max`.
pub const UDP_BUFFER_BYTES: usize = 4 * 1024 * 1024;
/// What a stream may hold waiting to be written, past which its client is too slow and the
/// stream is dropped (ICE then tries UDP or another stream).
const TCP_OUTBOX_BYTES: usize = 1024 * 1024;
/// How long a stream may go without one of its packets being taken by a connection.
pub const TCP_UNIDENTIFIED_SECONDS: u64 = 10;
/// Streams a thread holds at once. A thread holding this many takes a new stream in place of its
/// oldest unidentified one, so streams that never identify cannot keep a caller out.
pub const MAX_TCP_STREAMS: usize = 4096;
/// Unidentified streams one source (`Source`) may hold on a thread at once; one more is closed
/// as it is accepted. Generous, since a carrier NAT puts many callers behind one address and a
/// caller's stream identifies within a round trip: a source at the cap is either an attacker,
/// who holds at most a sixteenth of the thread this way, or more callers starting TCP at the
/// same moment than any NAT holds.
pub const MAX_UNIDENTIFIED_PER_SOURCE: usize = 256;
/// Streams one connection may hold, counting only those whose packets it has taken. A client
/// opens one to each of the server's TCP candidates from each of its addresses, and another as
/// it moves network, while one it moved from may stay open with nothing on it; past this many,
/// the one whose packet the connection took longest ago is closed for the new one.
pub const MAX_TCP_STREAMS_PER_CONNECTION: usize = 8;

/// Whom an unidentified stream is counted against: an IPv4 address, or an IPv6 /64, which one
/// subscriber holds whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Source(IpAddr);

impl Source {
    pub fn of(peer: SocketAddr) -> Self {
        match peer.ip() {
            IpAddr::V4(v4) => Self(IpAddr::V4(v4)),
            IpAddr::V6(v6) => {
                let network = u128::from(v6) & !((1u128 << 64) - 1);
                Self(IpAddr::V6(Ipv6Addr::from(network)))
            }
        }
    }
}

pub struct Listener {
    pub udp: UdpSocket,
    pub tcp: TcpListener,
    /// Where str0m is told packets arrive over each: the announced address when there is one,
    /// since that is what its candidates name, on the port each is bound to.
    pub udp_local: SocketAddr,
    pub tcp_local: SocketAddr,
    /// When `tcp` is next tried after its accept failed; it is left out of the thread's wait
    /// until then.
    pub accept_backoff: aspen_sockets::AcceptBackoff,
}

/// How many free UDP ports `Listener::bind` tries, given port 0, for one whose number TCP also
/// has free.
const EPHEMERAL_ATTEMPTS: u32 = 16;

impl Listener {
    /// Binds UDP and TCP on `port` of `ip`. Port 0, as tests and `estimate-capacity` give,
    /// takes a free UDP port and the same for TCP, trying other ports while something else
    /// holds that one over TCP (`EPHEMERAL_ATTEMPTS`).
    pub fn bind(
        ip: std::net::IpAddr,
        announced: Option<std::net::IpAddr>,
        port: u16,
    ) -> io::Result<Self> {
        let mut attempts = if port == 0 { EPHEMERAL_ATTEMPTS } else { 1 };
        let (udp, tcp, port, bound) = loop {
            let bound = SocketAddr::new(ip, port);
            let udp = aspen_sockets::std_udp_socket(bound, Some(UDP_BUFFER_BYTES))
                .map_err(|e| io::Error::new(e.kind(), format!("media UDP on {bound}: {e}")))?;
            let port = udp.local_addr()?.port();
            let bound = SocketAddr::new(ip, port);
            match aspen_sockets::std_tcp_listener(bound) {
                Ok(tcp) => break (udp, tcp, port, bound),
                Err(e) if e.kind() == io::ErrorKind::AddrInUse && attempts > 1 => attempts -= 1,
                Err(e) => {
                    return Err(io::Error::new(
                        e.kind(),
                        format!("media TCP on {bound}: {e}"),
                    ));
                }
            }
        };
        if let Ok((receive, _)) = aspen_sockets::buffer_sizes(&udp)
            && receive < UDP_BUFFER_BYTES
        {
            tracing::warn!(
                "media UDP on {bound} has a {receive}-byte receive buffer, less than the \
                 {UDP_BUFFER_BYTES} asked for; raise net.core.rmem_max (and wmem_max) or bursts of \
                 joins may drop packets"
            );
        }
        let shown = announced.unwrap_or(ip);
        Ok(Self {
            udp_local: SocketAddr::new(shown, port),
            tcp_local: SocketAddr::new(shown, tcp.local_addr()?.port()),
            udp,
            tcp,
            accept_backoff: aspen_sockets::AcceptBackoff::new(),
        })
    }

    /// A host candidate over UDP and a passive one over TCP, as every connection is offered.
    pub fn candidates(&self) -> [Candidate; 2] {
        [
            Candidate::host(self.udp_local, "udp").expect("a host candidate for a bound address"),
            Candidate::builder()
                .tcp()
                .host(self.tcp_local)
                .tcptype(TcpType::Passive)
                .build()
                .expect("a passive TCP candidate for a bound address"),
        ]
    }
}

/// An accepted TCP stream.
pub struct Stream {
    pub stream: TcpStream,
    pub peer: SocketAddr,
    /// The listener (media address) it was accepted on.
    pub listener: usize,
    /// Which stream of the thread's this is, never reused: what is noted of a stream by its
    /// place (its readiness, its turn to expire) is told from a later stream in the same place
    /// by this.
    pub serial: u64,
    read: Vec<u8>,
    outbox: VecDeque<u8>,
    pub accepted_at: Instant,
    /// The connection that has taken its packets, which it closes with itself; `None` until one
    /// has, while the stream is unidentified.
    pub connection: Option<usize>,
    /// When its connection last took one of its packets.
    pub last_taken: Instant,
}

impl Stream {
    pub fn new(
        stream: TcpStream,
        peer: SocketAddr,
        listener: usize,
        serial: u64,
    ) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        let now = Instant::now();
        Ok(Self {
            stream,
            peer,
            listener,
            serial,
            read: Vec::new(),
            outbox: VecDeque::new(),
            accepted_at: now,
            connection: None,
            last_taken: now,
        })
    }

    /// Reads what has arrived and gives each whole packet to `packet`; `Err` when the stream has
    /// ended or broke.
    pub fn receive(&mut self, packet: &mut dyn FnMut(&[u8])) -> io::Result<()> {
        let mut buf = [0u8; 16 * 1024];
        loop {
            match self.stream.read(&mut buf) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.read.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        let mut at = 0;
        while self.read.len() - at >= 2 {
            let size = u16::from_be_bytes([self.read[at], self.read[at + 1]]) as usize;
            if self.read.len() - at - 2 < size {
                break;
            }
            packet(&self.read[at + 2..at + 2 + size]);
            at += 2 + size;
        }
        self.read.drain(..at);
        Ok(())
    }

    /// Queues one packet, framed, and writes what the socket takes; `Err` when the client has
    /// fallen too far behind.
    pub fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        let size = u16::try_from(packet.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        if self.outbox.len() + 2 + packet.len() > TCP_OUTBOX_BYTES {
            return Err(io::Error::other("TCP stream outbox full"));
        }
        self.outbox.extend(size.to_be_bytes());
        self.outbox.extend(packet);
        self.flush()
    }

    pub fn flush(&mut self) -> io::Result<()> {
        while !self.outbox.is_empty() {
            let (front, _) = self.outbox.as_slices();
            match self.stream.write(front) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    self.outbox.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Whether it waits to write, which only a level-triggered wait asks of it.
    #[cfg(not(target_os = "linux"))]
    pub fn wants_write(&self) -> bool {
        !self.outbox.is_empty()
    }
}

/// How many ready streams one `epoll_wait` hands back; more are read by asking again.
#[cfg(target_os = "linux")]
const READY_BATCH: usize = 256;

/// Which of a thread's TCP streams are ready to read or write, so that a pass touches only those.
/// On Linux the streams are in an epoll set whose own descriptor is what the thread's wait polls,
/// so the wait and its answer cost what is ready rather than what is held: polling a few thousand
/// idle sockets directly costs the kernel half a millisecond a pass, and more to sleep on them.
/// Elsewhere each stream is polled beside the thread's sockets.
pub struct StreamReadiness {
    #[cfg(target_os = "linux")]
    epoll: std::os::fd::OwnedFd,
    #[cfg(target_os = "linux")]
    events: Vec<libc::epoll_event>,
}

impl StreamReadiness {
    pub fn new() -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::FromRawFd;
            // SAFETY: `epoll_create1` takes flags alone, and returns a new descriptor or -1.
            let fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                // SAFETY: `fd` was just opened, and nothing else owns it.
                epoll: unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) },
                events: vec![libc::epoll_event { events: 0, u64: 0 }; READY_BATCH],
            })
        }
        #[cfg(not(target_os = "linux"))]
        Ok(Self {})
    }

    /// Watches `stream`, at place `index` among the thread's streams, until it is closed, which
    /// takes it out of the set. Edge-triggered: a stream is reported as it becomes readable or
    /// writable, so each report is acted on in full, `Stream::receive` and `Stream::flush` going
    /// on until the socket would block.
    pub fn add(&self, stream: &Stream, index: usize) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let mut event = libc::epoll_event {
                events: (libc::EPOLLIN | libc::EPOLLOUT | libc::EPOLLRDHUP | libc::EPOLLET) as u32,
                u64: index as u64,
            };
            // SAFETY: both descriptors are open, and `event` outlives the call.
            let added = unsafe {
                libc::epoll_ctl(
                    self.epoll.as_raw_fd(),
                    libc::EPOLL_CTL_ADD,
                    stream.stream.as_raw_fd(),
                    &mut event,
                )
            };
            if added < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = (stream, index);
        Ok(())
    }

    /// Adds to `fds` what the thread's wait polls for its streams.
    pub fn poll_fds(&self, streams: &[Option<Stream>], fds: &mut Vec<libc::pollfd>) {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            let _ = streams;
            fds.push(libc::pollfd {
                fd: self.epoll.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        #[cfg(not(target_os = "linux"))]
        {
            use std::os::fd::AsRawFd;
            for stream in streams.iter().flatten() {
                let mut events = libc::POLLIN;
                if stream.wants_write() {
                    events |= libc::POLLOUT;
                }
                fds.push(libc::pollfd {
                    fd: stream.stream.as_raw_fd(),
                    events,
                    revents: 0,
                });
            }
        }
    }

    /// After the wait, given what `poll_fds` added as `fds`: each stream ready, by place and
    /// serial, with what it is ready for in poll's flags.
    pub fn ready(
        &mut self,
        streams: &[Option<Stream>],
        fds: &[libc::pollfd],
        ready: &mut Vec<(usize, u64, libc::c_short)>,
    ) {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            if fds.first().is_none_or(|fd| fd.revents == 0) {
                return;
            }
            loop {
                // SAFETY: `events` holds `READY_BATCH` entries for the kernel to fill, and a
                // timeout of zero returns at once.
                let count = unsafe {
                    libc::epoll_wait(
                        self.epoll.as_raw_fd(),
                        self.events.as_mut_ptr(),
                        READY_BATCH as libc::c_int,
                        0,
                    )
                };
                let Ok(count) = usize::try_from(count) else {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    tracing::warn!("media TCP readiness: {error}");
                    return;
                };
                for event in &self.events[..count] {
                    let index = event.u64 as usize;
                    let Some(stream) = streams.get(index).and_then(Option::as_ref) else {
                        continue;
                    };
                    let mut flags = 0;
                    for (epoll, poll) in [
                        (libc::EPOLLIN, libc::POLLIN),
                        (libc::EPOLLRDHUP, libc::POLLIN),
                        (libc::EPOLLOUT, libc::POLLOUT),
                        (libc::EPOLLHUP, libc::POLLHUP),
                        (libc::EPOLLERR, libc::POLLERR),
                    ] {
                        if event.events & epoll as u32 != 0 {
                            flags |= poll;
                        }
                    }
                    ready.push((index, stream.serial, flags));
                }
                if count < READY_BATCH {
                    return;
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        ready.extend(
            streams
                .iter()
                .enumerate()
                .filter_map(|(index, stream)| Some((index, stream.as_ref()?.serial)))
                .zip(fds)
                .filter(|(_, fd)| fd.revents != 0)
                .map(|((index, serial), fd)| (index, serial, fd.revents)),
        );
    }
}

/// The ICE username fragment a STUN binding request addresses, `local:remote` in its USERNAME,
/// so a first packet finds its connection without asking every connection.
pub fn stun_local_ufrag(packet: &[u8]) -> Option<&str> {
    // A STUN message: type (a binding request is 0x0001), length, the magic cookie.
    if packet.len() < 20 || packet[0] & 0xc0 != 0 || packet[4..8] != [0x21, 0x12, 0xa4, 0x42] {
        return None;
    }
    let length = u16::from_be_bytes([packet[2], packet[3]]) as usize;
    let body = packet.get(20..20 + length)?;
    let mut at = 0;
    while at + 4 <= body.len() {
        let kind = u16::from_be_bytes([body[at], body[at + 1]]);
        let size = u16::from_be_bytes([body[at + 2], body[at + 3]]) as usize;
        let value = body.get(at + 4..at + 4 + size)?;
        if kind == 0x0006 {
            let username = std::str::from_utf8(value).ok()?;
            return username.split(':').next();
        }
        // Attributes are padded to four bytes.
        at += 4 + size.div_ceil(4) * 4;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_binding_requests_username_names_the_connection() {
        let username = b"abcd:wxyz";
        let mut packet = vec![0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42];
        packet.extend([0u8; 12]);
        // USERNAME, nine bytes, padded to twelve.
        let mut attribute = vec![0x00, 0x06, 0x00, username.len() as u8];
        attribute.extend(username);
        attribute.extend([0u8; 3]);
        let length = attribute.len() as u16;
        packet[2..4].copy_from_slice(&length.to_be_bytes());
        packet.extend(attribute);
        assert_eq!(stun_local_ufrag(&packet), Some("abcd"));
        // Not STUN: an RTP packet's first byte has its version bits set.
        assert_eq!(stun_local_ufrag(&[0x80; 40]), None);
    }

    #[test]
    fn an_ipv6_source_is_its_64() {
        let at = |text: &str| Source::of(SocketAddr::new(text.parse().unwrap(), 1));
        assert_eq!(at("2001:db8:1:2::1"), at("2001:db8:1:2:ffff::9"));
        assert_ne!(at("2001:db8:1:2::1"), at("2001:db8:1:3::1"));
        assert_ne!(at("192.0.2.1"), at("192.0.2.2"));
    }
}
