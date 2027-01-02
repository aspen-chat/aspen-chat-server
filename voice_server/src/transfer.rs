//! What file transfers between the people of a call need from this server: STUN, so that two
//! devices can find the addresses a direct connection would use, and a TURN relay for transfers
//! that go through the server, on one UDP port (`[transfer]`). The offers and transfers
//! themselves are the rooms' (`rooms`); this is the network side.
//!
//! The relay is for transfers between participants of calls here and nothing else:
//! - It authenticates a transfer's credentials only while that transfer is live, and deletes
//!   its allocations the moment it ends, so a cancelled transfer stops at the relay too.
//! - One side of one transfer holds at most `ADDRESSES_PER_CREDENTIAL` allocations: its
//!   credentials are accepted from that many client addresses and no more, and an allocation is
//!   bound to the address that asked for it, so no one can take the relay's ports with a
//!   credential handed out for one transfer.
//! - It forwards only between live allocations of its own (`LivePorts`): never to another port
//!   of the relay range on this machine that no allocation holds, whatever may be listening
//!   there. Every transfer through it is relayed at
//!   both ends (a relay candidate pairs only with the other side's relay candidate), so it is
//!   never an open relay to the rest of the internet. Traffic between two allocations is looped
//!   back inside the server rather than sent to its own public address, which a server behind
//!   NAT may not reach.
//! - Everything it forwards shares one rate of `relay_mbps` for the whole server. It is shaped
//!   rather than policed: what arrives faster waits in one queue, in order, and a pacer sends it
//!   at the rate, so a transfer's congestion control sees delay and settles near the rate. Past
//!   half full, the queue drops the odd datagram, more often the fuller it is (random early
//!   drop), so a sender slows on one loss it recovers from at once, rather than filling the
//!   queue and losing a run of datagrams, which stalls it until a retransmission timeout. The queue is beside the
//!   TURN server's read loop, never in it, so waiting data holds up no one's control messages.
//! - What `turn` keeps for the nonces it hands out grows with nothing a client sends: a gate in
//!   front of it answers requests without credentials itself, and hands it only requests signed
//!   with a live transfer's credentials (`gate`).
//!
//! The data channel between the two devices is encrypted end to end (DTLS), so the relay
//! carries only ciphertext.

mod gate;

use crate::config::{MediaAddress, TransferConfig};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use rand::RngExt as _;
use sha2::Sha256;
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tracing::{info, warn};
use turn::auth::{AuthHandler, generate_auth_key};
use turn::relay::RelayAddressGenerator;
use turn::server::Server;
use turn::server::config::{ConnConfig, ServerConfig};
use uuid::Uuid;
use voice_protocol::signal::{IceServer, TransferMode, TransferPolicy, TransferRole};
use webrtc_util::Conn;

/// The realm TURN credentials are for.
const REALM: &str = "aspen";
/// The client addresses one side of one transfer may use the relay from, and so the most
/// allocations it holds (the relay listens on one socket for each address family, so each
/// allocation is one client address). A browser allocates from each network interface it
/// gathers on, once over each family the interface has; four leave room for both families of
/// a second interface, or of one change of address on the way.
const ADDRESSES_PER_CREDENTIAL: usize = 4;
/// How much the relay holds waiting to be sent, in seconds of its rate.
const QUEUE_SECONDS: f64 = 0.2;
/// The least it holds, so that a slow rate still queues a window's worth.
const MIN_QUEUE_BYTES: usize = 256 * 1024;
/// The chance of dropping a datagram when the queue is all but full; it rises from nothing at
/// half full.
const MAX_EARLY_DROP: f64 = 0.02;
/// How far the pacer may get ahead of its rate after a pause, in seconds of the rate: enough
/// to fill the gaps a timer's resolution leaves, too little to let a burst through.
const PACER_BURST_SECONDS: f64 = 0.002;
/// The least it may get ahead, so that one full-sized datagram always fits.
const MIN_PACER_BURST_BYTES: f64 = 16.0 * 1024.0;

/// The server's STUN and TURN, and the transfers whose credentials it accepts.
pub struct Relay {
    policy: TransferPolicy,
    /// Where clients reach STUN and TURN, one for each media address, as ICE server URLs
    /// name them: an IPv6 address in brackets.
    hosts: Vec<String>,
    port: u16,
    secret: [u8; 32],
    live: Arc<Mutex<LiveCredentials>>,
    server: Server,
    #[cfg(test)]
    listening: Vec<SocketAddr>,
    #[cfg(test)]
    nonces: Arc<gate::Nonces>,
}

/// The credentials of live transfers, by username, with the client addresses each has been
/// accepted from.
type LiveCredentials = HashMap<String, HashSet<SocketAddr>>;

/// The relay ports live allocations hold, the only ones the relay sends to or takes from. An
/// allocation's port is added as it is made and removed as it closes or is dropped.
#[derive(Default)]
struct LivePorts(Mutex<HashSet<u16>>);

impl LivePorts {
    fn add(&self, port: u16) {
        self.0.lock().expect("live ports").insert(port);
    }

    fn remove(&self, port: u16) {
        self.0.lock().expect("live ports").remove(&port);
    }

    fn holds(&self, port: u16) -> bool {
        self.0.lock().expect("live ports").contains(&port)
    }
}

impl Relay {
    /// Starts STUN and TURN on `config.port` of each of `addresses` (the media addresses
    /// clients already reach), relaying at most `config.relay_mbps` in all.
    pub async fn start(
        config: &TransferConfig,
        addresses: &[MediaAddress],
    ) -> anyhow::Result<Self> {
        let (bind, announced) = relay_address(addresses).await?;
        let live: Arc<Mutex<LiveCredentials>> = Arc::default();
        let secret = rand::rng().random::<[u8; 32]>();
        let relaying = config.relay_mbps > 0;
        let allocations = Allocations {
            bind,
            announced,
            min_port: config.relay_min_port,
            max_port: config.relay_max_port,
            next: Arc::new(AtomicU16::new(config.relay_min_port)),
            pacer: Pacer::start(config.relay_mbps),
            live: Arc::default(),
        };
        let credentials = Arc::new(Credentials {
            relaying,
            secret,
            live: live.clone(),
        });
        let nonces = gate::Nonces::new();
        let mut conn_configs = Vec::new();
        #[cfg(test)]
        let mut listening = Vec::new();
        for address in addresses {
            let listen = SocketAddr::new(address.ip, config.port);
            let listener = aspen_sockets::udp_socket(listen)
                .map_err(|e| anyhow::anyhow!("could not bind {listen}: {e}"))?;
            #[cfg(test)]
            listening.push(listener.local_addr()?);
            conn_configs.push(ConnConfig {
                conn: Arc::new(gate::Gate::new(
                    listener,
                    credentials.clone(),
                    nonces.clone(),
                    gate::Peers {
                        announced,
                        live: allocations.live.clone(),
                    },
                )),
                relay_addr_generator: Box::new(allocations.clone()),
            });
        }
        let server = Server::new(ServerConfig {
            conn_configs,
            realm: REALM.to_string(),
            auth_handler: credentials,
            channel_bind_timeout: std::time::Duration::from_secs(0),
            alloc_close_notify: None,
        })
        .await?;
        info!(
            port = config.port,
            relay_mbps = config.relay_mbps,
            "STUN and TURN listening for file transfers"
        );
        Ok(Self {
            policy: TransferPolicy {
                relay_mbps: relaying.then_some(config.relay_mbps),
            },
            hosts: addresses.iter().map(url_host).collect(),
            port: config.port,
            secret,
            live,
            server,
            #[cfg(test)]
            listening,
            #[cfg(test)]
            nonces,
        })
    }

    /// One URL for each address STUN and TURN listen on; a client uses those it can reach.
    fn urls(&self, url: impl Fn(&str, u16) -> String) -> Vec<String> {
        self.hosts.iter().map(|host| url(host, self.port)).collect()
    }

    /// Whether transfers may be relayed here, and how fast.
    pub fn policy(&self) -> TransferPolicy {
        self.policy.clone()
    }

    /// Opens one side (`role`) of the transfer of the offer this server recorded as `record` to
    /// `receiver`, and says which ICE servers it uses: STUN, unless the transfer is relayed
    /// only, and TURN with credentials for this side of this transfer alone, when the server
    /// relays. The offer is named by the id this server made for it, never the one its sender's
    /// client chose, so no client can make its transfer's credentials those of another's.
    pub fn open(
        &self,
        record: Uuid,
        receiver: Uuid,
        role: TransferRole,
        mode: TransferMode,
    ) -> Vec<IceServer> {
        let mut servers = Vec::new();
        if mode == TransferMode::DirectPreferred {
            servers.push(IceServer {
                urls: self.urls(|host, port| format!("stun:{host}:{port}")),
                username: None,
                credential: None,
            });
        }
        if self.policy.relay_mbps.is_some() {
            let username = username(record, receiver, role);
            let credential = password(&self.secret, &username);
            self.live
                .lock()
                .expect("live transfers")
                .entry(username.clone())
                .or_default();
            servers.push(IceServer {
                urls: self.urls(|host, port| format!("turn:{host}:{port}?transport=udp")),
                username: Some(username),
                credential: Some(credential),
            });
        }
        servers
    }

    /// Ends one side of the transfer of the offer recorded as `record` to `receiver` at the
    /// relay: its credentials stop working and its allocations close.
    pub async fn close(&self, record: Uuid, receiver: Uuid, role: TransferRole) {
        let username = username(record, receiver, role);
        let was_live = self
            .live
            .lock()
            .expect("live transfers")
            .remove(&username)
            .is_some();
        if was_live && let Err(e) = self.server.delete_allocations_by_username(username).await {
            warn!(
                error = e.to_string(),
                "could not close a transfer's allocations"
            );
        }
    }

    pub async fn shutdown(&self) {
        if let Err(e) = self.server.close().await {
            warn!(error = e.to_string(), "closing STUN and TURN failed");
        }
    }
}

/// Names one side of one transfer: a sender with several receivers holds one per transfer.
/// `record` is the server's id for the offer, unique on this server.
fn username(record: Uuid, receiver: Uuid, role: TransferRole) -> String {
    let side = match role {
        TransferRole::Sender => "s",
        TransferRole::Receiver => "r",
    };
    format!("{record}:{receiver}:{side}")
}

fn password(secret: &[u8], username: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("any key length");
    mac.update(username.as_bytes());
    STANDARD.encode(mac.finalize().into_bytes())
}

/// Accepts the credentials of live transfers, only while the server relays, and from at most
/// `ADDRESSES_PER_CREDENTIAL` client addresses each.
struct Credentials {
    relaying: bool,
    secret: [u8; 32],
    live: Arc<Mutex<LiveCredentials>>,
}

impl Credentials {
    /// The key `username`'s requests are signed with, while its transfer is live and the server
    /// relays; it notes no address, as `auth_handle` does.
    fn key(&self, username: &str, realm: &str) -> Option<Vec<u8>> {
        let live = self.relaying
            && self
                .live
                .lock()
                .expect("live transfers")
                .contains_key(username);
        live.then(|| generate_auth_key(username, realm, &password(&self.secret, username)))
    }
}

impl AuthHandler for Credentials {
    fn auth_handle(
        &self,
        username: &str,
        realm: &str,
        src_addr: SocketAddr,
    ) -> Result<Vec<u8>, turn::Error> {
        if !self.relaying {
            return Err(turn::Error::Other("this server does not relay".to_string()));
        }
        {
            let mut live = self.live.lock().expect("live transfers");
            let Some(addresses) = live.get_mut(username) else {
                return Err(turn::Error::Other("no such transfer".to_string()));
            };
            // Every request of an allocation comes from the address that made it, so counting
            // addresses counts allocations, and an allocation already made keeps working.
            if !addresses.contains(&src_addr) {
                if addresses.len() >= ADDRESSES_PER_CREDENTIAL {
                    return Err(turn::Error::Other(
                        "this transfer already relays from as many addresses as it may".to_string(),
                    ));
                }
                addresses.insert(src_addr);
            }
        }
        Ok(generate_auth_key(
            username,
            realm,
            &password(&self.secret, username),
        ))
    }
}

/// One datagram waiting to be relayed.
struct Datagram {
    socket: Arc<UdpSocket>,
    to: SocketAddr,
    data: Vec<u8>,
}

/// The relay's shared rate: one queue for every allocation, sent from in order at `relay_mbps`.
struct Pacer {
    queue: mpsc::UnboundedSender<Datagram>,
    /// Bytes waiting in the queue.
    queued: Arc<AtomicUsize>,
    limit: usize,
}

impl Pacer {
    fn start(mbps: u32) -> Arc<Self> {
        let rate = f64::from(mbps) * 1_000_000.0 / 8.0;
        let limit = ((rate * QUEUE_SECONDS) as usize).max(MIN_QUEUE_BYTES);
        let burst = (rate * PACER_BURST_SECONDS).max(MIN_PACER_BURST_BYTES);
        let (queue, mut waiting) = mpsc::unbounded_channel::<Datagram>();
        let queued = Arc::new(AtomicUsize::new(0));
        let sent = queued.clone();
        tokio::spawn(async move {
            let mut tokens = burst;
            let mut then = Instant::now();
            while let Some(datagram) = waiting.recv().await {
                let size = datagram.data.len() as f64;
                loop {
                    let now = Instant::now();
                    tokens = (tokens + now.duration_since(then).as_secs_f64() * rate).min(burst);
                    then = now;
                    if tokens >= size || rate == 0.0 {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_secs_f64((size - tokens) / rate))
                        .await;
                }
                tokens -= size;
                sent.fetch_sub(datagram.data.len(), Ordering::Relaxed);
                if datagram
                    .socket
                    .send_to(&datagram.data, datagram.to)
                    .await
                    .is_ok()
                {
                    metrics::counter!(aspen_metrics::voice::RELAYED_BYTES)
                        .increment(datagram.data.len() as u64);
                }
            }
        });
        Arc::new(Self {
            queue,
            queued,
            limit,
        })
    }

    /// Queues a datagram to be sent at the rate; false when it is dropped, early or because the
    /// queue is full.
    fn offer(&self, datagram: Datagram) -> bool {
        let size = datagram.data.len();
        let half = self.limit / 2;
        let waiting = self.queued.load(Ordering::Relaxed);
        if waiting > half {
            let fullness = (waiting - half) as f64 / half as f64;
            if rand::rng().random::<f64>() < fullness * MAX_EARLY_DROP {
                return false;
            }
        }
        if self.queued.fetch_add(size, Ordering::Relaxed) + size > self.limit {
            self.queued.fetch_sub(size, Ordering::Relaxed);
            return false;
        }
        if self.queue.send(datagram).is_err() {
            self.queued.fetch_sub(size, Ordering::Relaxed);
            return false;
        }
        true
    }
}

/// `address` as the host of a STUN or TURN URL.
fn url_host(address: &MediaAddress) -> String {
    let host = address.host();
    match host.parse() {
        Ok(IpAddr::V6(ip)) => format!("[{ip}]"),
        _ => host,
    }
}

/// The interface relay sockets bind and the address every allocation is announced at: those of
/// the IPv4 media address when there is one, else the IPv6 one's. Every allocation has the one
/// address, whichever family its client reached the relay over, because a transfer's two relay
/// candidates pair only when they are of one family; and IPv4 when there is a choice, because
/// that is what a TURN client asking for no family expects (`Allocations::allocate_conn`).
async fn relay_address(addresses: &[MediaAddress]) -> anyhow::Result<(IpAddr, IpAddr)> {
    let address = addresses
        .iter()
        .find(|address| address.ip.is_ipv4())
        .or(addresses.first())
        .ok_or_else(|| anyhow::anyhow!("no media address to relay on"))?;
    let host = address.host();
    let announced = tokio::net::lookup_host((host.as_str(), 0))
        .await?
        .map(|resolved| resolved.ip())
        .find(|ip| ip.is_ipv4() == address.ip.is_ipv4())
        .ok_or_else(|| {
            let family = if address.ip.is_ipv4() { "IPv4" } else { "IPv6" };
            anyhow::anyhow!("{host} has no {family} address to relay on")
        })?;
    Ok((address.ip, announced))
}

/// Makes each allocation's relay socket: a port from the relay range, announced at the relay
/// address, wrapped so it forwards only to other allocations, at the shared rate. Its clones,
/// one for each socket the relay listens on, share the range and the live ports.
#[derive(Clone)]
struct Allocations {
    bind: IpAddr,
    announced: IpAddr,
    min_port: u16,
    max_port: u16,
    next: Arc<AtomicU16>,
    pacer: Arc<Pacer>,
    live: Arc<LivePorts>,
}

#[async_trait]
impl RelayAddressGenerator for Allocations {
    fn validate(&self) -> Result<(), turn::Error> {
        Ok(())
    }

    async fn allocate_conn(
        &self,
        use_ipv4: bool,
        _requested_port: u16,
    ) -> Result<(Arc<dyn Conn + Send + Sync>, SocketAddr), turn::Error> {
        // A client that asks for no family is taken to ask for IPv4, so on a server with
        // IPv6 alone every request is given its one address; where the address is IPv4, a
        // request for IPv6 is refused, as a relay without that family does.
        if !use_ipv4 && self.announced.is_ipv4() {
            return Err(turn::Error::Other(
                "transfers are relayed over IPv4".to_string(),
            ));
        }
        let span = u32::from(self.max_port - self.min_port) + 1;
        for _ in 0..span {
            let offset = u32::from(self.next.fetch_add(1, Ordering::Relaxed)) % span;
            let port = self.min_port + offset as u16;
            if let Ok(socket) = UdpSocket::bind(SocketAddr::new(self.bind, port)).await {
                self.live.add(port);
                let conn = RelayConn {
                    port,
                    live: self.live.clone(),
                    socket: Arc::new(socket),
                    announced: self.announced,
                    loopback: match self.bind {
                        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
                        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
                        bound => bound,
                    },
                    pacer: self.pacer.clone(),
                };
                return Ok((Arc::new(conn), SocketAddr::new(self.announced, port)));
            }
        }
        Err(turn::Error::Other("every relay port is taken".to_string()))
    }
}

/// One allocation's relay socket.
struct RelayConn {
    /// Its port, live in `live` until it closes or is dropped.
    port: u16,
    live: Arc<LivePorts>,
    socket: Arc<UdpSocket>,
    /// The address allocations are announced at.
    announced: IpAddr,
    /// Where another allocation is reached from inside the server.
    loopback: IpAddr,
    pacer: Arc<Pacer>,
}

impl RelayConn {
    /// Whether `port` is another live allocation's.
    fn is_relay_port(&self, port: u16) -> bool {
        port != self.port && self.live.holds(port)
    }
}

impl Drop for RelayConn {
    fn drop(&mut self) {
        self.live.remove(self.port);
    }
}

#[async_trait]
impl Conn for RelayConn {
    async fn connect(&self, addr: SocketAddr) -> Result<(), webrtc_util::Error> {
        self.socket.connect(addr).await?;
        Ok(())
    }

    async fn recv(&self, buf: &mut [u8]) -> Result<usize, webrtc_util::Error> {
        Ok(self.socket.recv(buf).await?)
    }

    /// What another allocation sent, named by its announced address as the peer knows it.
    async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr), webrtc_util::Error> {
        loop {
            let (n, from) = self.socket.recv_from(buf).await?;
            if from.ip() == self.loopback && self.is_relay_port(from.port()) {
                return Ok((n, SocketAddr::new(self.announced, from.port())));
            }
            // Nothing but another allocation may send through the relay.
        }
    }

    async fn send(&self, buf: &[u8]) -> Result<usize, webrtc_util::Error> {
        Ok(self.socket.send(buf).await?)
    }

    /// Queues for another allocation at the shared rate; anything else, and what overflows the
    /// queue, is dropped as though sent, which is what a relay does with what it will not carry.
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> Result<usize, webrtc_util::Error> {
        if target.ip() != self.announced || !self.is_relay_port(target.port()) {
            return Ok(buf.len());
        }
        let queued = self.pacer.offer(Datagram {
            socket: self.socket.clone(),
            to: SocketAddr::new(self.loopback, target.port()),
            data: buf.to_vec(),
        });
        if !queued {
            metrics::counter!(aspen_metrics::voice::RELAY_DROPPED_BYTES)
                .increment(buf.len() as u64);
        }
        Ok(buf.len())
    }

    fn local_addr(&self) -> Result<SocketAddr, webrtc_util::Error> {
        Ok(self.socket.local_addr()?)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        self.socket.peer_addr().ok()
    }

    async fn close(&self) -> Result<(), webrtc_util::Error> {
        self.live.remove(self.port);
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_pacer_sends_at_its_rate_and_drops_only_what_overflows() {
        let receiver = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let to = receiver.local_addr().unwrap();
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let pacer = Pacer::start(8); // a megabyte a second; its queue holds 256 KiB
        let datagram = || Datagram {
            socket: socket.clone(),
            to,
            data: vec![0; 1000],
        };
        let started = Instant::now();
        let accepted = (0..400).filter(|_| pacer.offer(datagram())).count();
        // The queue takes 256 KiB of the 400 KB offered at once, and drops the rest.
        assert!((250..=265).contains(&accepted), "{accepted}");
        let mut buf = [0u8; 2000];
        for _ in 0..accepted {
            receiver.recv_from(&mut buf).await.unwrap();
        }
        // About a quarter of a second at a megabyte a second.
        let took = started.elapsed().as_secs_f64();
        assert!((0.2..0.4).contains(&took), "{took}");
    }

    #[tokio::test]
    async fn the_relay_forwards_only_between_live_allocations() {
        let live = Arc::new(LivePorts::default());
        let pacer = Pacer::start(8);
        let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let conn = |port: u16| RelayConn {
            port,
            live: live.clone(),
            socket: socket.clone(),
            announced: IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)),
            loopback: IpAddr::V4(Ipv4Addr::LOCALHOST),
            pacer: pacer.clone(),
        };
        live.add(42000);
        live.add(42001);
        let a = conn(42000);
        let b = conn(42001);
        assert!(a.is_relay_port(42001));
        // A port of the range no allocation holds, and its own, are not relayed to.
        assert!(!a.is_relay_port(42002));
        assert!(!a.is_relay_port(42000));
        drop(b);
        assert!(!a.is_relay_port(42001));
        a.close().await.unwrap();
        assert!(!live.holds(42000));
    }

    fn media(ip: &str, announced: Option<&str>) -> MediaAddress {
        MediaAddress {
            ip: ip.parse().unwrap(),
            announced: announced.map(str::to_string),
        }
    }

    #[test]
    fn urls_bracket_ipv6_addresses() {
        assert_eq!(
            url_host(&media("0.0.0.0", Some("203.0.113.10"))),
            "203.0.113.10"
        );
        assert_eq!(
            url_host(&media("::", Some("2001:db8::10"))),
            "[2001:db8::10]"
        );
        assert_eq!(url_host(&media("2001:db8::7", None)), "[2001:db8::7]");
        assert_eq!(
            url_host(&media("::", Some("voice.example.org"))),
            "voice.example.org"
        );
    }

    #[tokio::test]
    async fn allocations_are_announced_at_ipv4_when_there_is_one() {
        let v4 = media("0.0.0.0", Some("203.0.113.10"));
        let v6 = media("::", Some("2001:db8::10"));
        assert_eq!(
            relay_address(&[v6.clone(), v4]).await.unwrap(),
            ("0.0.0.0".parse().unwrap(), "203.0.113.10".parse().unwrap())
        );
        assert_eq!(
            relay_address(&[v6]).await.unwrap(),
            ("::".parse().unwrap(), "2001:db8::10".parse().unwrap())
        );
    }

    #[test]
    fn credentials_name_one_side_of_one_transfer() {
        let secret = [7; 32];
        let (offer, a, b) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let sender_side = username(offer, a, TransferRole::Sender);
        assert_ne!(sender_side, username(offer, a, TransferRole::Receiver));
        assert_ne!(sender_side, username(offer, b, TransferRole::Sender));
        assert_ne!(
            password(&secret, &sender_side),
            password(&secret, &username(offer, b, TransferRole::Sender))
        );
        let credentials = Credentials {
            relaying: true,
            secret,
            live: Arc::default(),
        };
        let from = SocketAddr::from(([192, 0, 2, 1], 5000));
        assert!(credentials.auth_handle(&sender_side, REALM, from).is_err());
        credentials
            .live
            .lock()
            .unwrap()
            .insert(sender_side.clone(), HashSet::new());
        assert_eq!(
            credentials.auth_handle(&sender_side, REALM, from).unwrap(),
            generate_auth_key(&sender_side, REALM, &password(&secret, &sender_side))
        );
        // Addresses are taken up to the limit, the next refused, and the first still works.
        let address = |n: usize| SocketAddr::from(([192, 0, 2, 1], 5000 + n as u16));
        for n in 1..ADDRESSES_PER_CREDENTIAL {
            assert!(
                credentials
                    .auth_handle(&sender_side, REALM, address(n))
                    .is_ok()
            );
        }
        let one_more = address(ADDRESSES_PER_CREDENTIAL);
        assert!(
            credentials
                .auth_handle(&sender_side, REALM, one_more)
                .is_err()
        );
        assert!(credentials.auth_handle(&sender_side, REALM, from).is_ok());
        let off = Credentials {
            relaying: false,
            ..credentials
        };
        assert!(off.auth_handle(&sender_side, REALM, from).is_err());
    }

    const LOOPBACK: &str = "127.0.0.1";

    /// A relaying server on loopback, with ports of its own for allocations.
    async fn relaying() -> Relay {
        let transfer = TransferConfig {
            relay_mbps: 8,
            port: 0,
            relay_min_port: 45100,
            relay_max_port: 45199,
        };
        Relay::start(&transfer, &[media(LOOPBACK, None)])
            .await
            .expect("relay")
    }

    /// A TURN client of the relay with one side's credentials, as a browser's is.
    async fn turn_client(relay: &Relay, servers: &[IceServer]) -> turn::client::Client {
        let turn = servers.last().expect("a TURN server");
        let client = turn::client::Client::new(turn::client::ClientConfig {
            stun_serv_addr: String::new(),
            turn_serv_addr: relay.listening[0].to_string(),
            username: turn.username.clone().expect("a username"),
            password: turn.credential.clone().expect("a credential"),
            realm: REALM.to_string(),
            software: String::new(),
            rto_in_ms: 0,
            conn: Arc::new(UdpSocket::bind((LOOPBACK, 0)).await.unwrap()),
            vnet: None,
        })
        .await
        .expect("a client");
        client.listen().await.expect("listens");
        client
    }

    #[tokio::test]
    async fn a_transfers_two_sides_allocate_and_reach_each_other_through_the_gate() {
        let relay = relaying().await;
        let (offer, receiver) = (Uuid::now_v7(), Uuid::now_v7());
        let mode = TransferMode::RelayOnly;
        let sender = relay.open(offer, receiver, TransferRole::Sender, mode);
        let receiving = relay.open(offer, receiver, TransferRole::Receiver, mode);
        let (a, b) = (
            turn_client(&relay, &sender).await,
            turn_client(&relay, &receiving).await,
        );
        let wait = std::time::Duration::from_secs(10);
        let a_relay = tokio::time::timeout(wait, a.allocate())
            .await
            .unwrap()
            .unwrap();
        let b_relay = tokio::time::timeout(wait, b.allocate())
            .await
            .unwrap()
            .unwrap();
        let (a_at, b_at) = (a_relay.local_addr().unwrap(), b_relay.local_addr().unwrap());
        // Each side permits the other (CreatePermission), then the sender's data arrives.
        b_relay.send_to(b"open", a_at).await.unwrap();
        a_relay.send_to(b"hello", b_at).await.unwrap();
        let mut buf = [0u8; 64];
        let (n, from) = tokio::time::timeout(wait, b_relay.recv_from(&mut buf))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((&buf[..n], from), (&b"hello"[..], a_at));
        // `turn` handed out one nonce, to the first signed request, and the gate replaced it.
        assert_eq!(relay.nonces.turn_issued(), 1);
        a.close().await.unwrap();
        b.close().await.unwrap();
    }

    /// Requests in the flood: as many of each kind as `FLOOD` allows.
    #[cfg(target_os = "linux")]
    const FLOOD: usize = 200_000;
    /// How many are in flight at once.
    #[cfg(target_os = "linux")]
    const FLOOD_WINDOW: usize = 200;
    /// How much the flood may grow the process by. What `turn` would keep for its nonces, were
    /// the requests to reach it, is over 100 bytes each.
    #[cfg(target_os = "linux")]
    const FLOOD_GROWTH_MIB: f64 = 8.0;

    /// Many requests without credentials, or signed by none that is live, leave nothing behind:
    /// `turn` hands out no nonce for them, and the process grows by no more than
    /// `FLOOD_GROWTH_MIB`. The flood runs alone in a process of its own, so that the growth is its
    /// alone.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_flood_of_requests_without_credentials_leaves_nothing_behind() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "transfer::tests::flood",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .unwrap();
        let out = String::from_utf8_lossy(&child.stdout);
        let err = String::from_utf8_lossy(&child.stderr);
        assert!(child.status.success(), "{out}{err}");
        // A filter that matched nothing would pass too.
        assert!(out.contains("1 passed"), "{out}{err}");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "run alone by a_flood_of_requests_without_credentials_leaves_nothing_behind"]
    async fn flood() {
        let relay = relaying().await;
        let servers = relay.open(
            Uuid::now_v7(),
            Uuid::now_v7(),
            TransferRole::Sender,
            TransferMode::RelayOnly,
        );
        let live = servers.last().unwrap().username.clone().unwrap();
        let socket = UdpSocket::bind((LOOPBACK, 0)).await.unwrap();
        let to = relay.listening[0];
        let request = |n: usize| {
            let mut setters: Vec<Box<dyn stun::message::Setter>> = vec![
                Box::new(stun::agent::TransactionId::new()),
                Box::new(stun::message::MessageType::new(
                    stun::message::METHOD_ALLOCATE,
                    stun::message::CLASS_REQUEST,
                )),
            ];
            // Without credentials; then signed as a transfer that is not live; then as a live one
            // with the wrong key; each with a nonce never handed out.
            let username = match n % 3 {
                0 => None,
                1 => Some(format!("{}:{}:s", Uuid::now_v7(), Uuid::now_v7())),
                _ => Some(live.clone()),
            };
            if let Some(username) = username {
                let nonce = format!("{n:x}-{n:x}");
                let key = generate_auth_key(&username, REALM, "a guess");
                setters.push(Box::new(stun::textattrs::TextAttribute::new(
                    stun::attributes::ATTR_USERNAME,
                    username,
                )));
                setters.push(Box::new(stun::textattrs::TextAttribute::new(
                    stun::attributes::ATTR_REALM,
                    REALM.to_string(),
                )));
                setters.push(Box::new(stun::textattrs::TextAttribute::new(
                    stun::attributes::ATTR_NONCE,
                    nonce,
                )));
                setters.push(Box::new(stun::integrity::MessageIntegrity(key)));
            }
            let mut message = stun::message::Message::new();
            message.build(&setters).unwrap();
            message.raw
        };
        // Sends `count` requests, a window at a time, and counts the answers.
        let send = async |count: usize| {
            let mut answered = 0;
            let mut buf = [0u8; 1500];
            for window in 0..count / FLOOD_WINDOW {
                for n in 0..FLOOD_WINDOW {
                    socket
                        .send_to(&request(window * FLOOD_WINDOW + n), to)
                        .await
                        .unwrap();
                }
                for _ in 0..FLOOD_WINDOW {
                    let wait = std::time::Duration::from_millis(500);
                    match tokio::time::timeout(wait, socket.recv_from(&mut buf)).await {
                        Ok(received) => {
                            received.unwrap();
                            answered += 1;
                        }
                        Err(_) => break,
                    }
                }
            }
            answered
        };
        let limit = std::time::Duration::from_secs(120);
        tokio::time::timeout(limit, send(10 * FLOOD_WINDOW))
            .await
            .expect("the warm-up ends in time");
        let before = resident_mib();
        let answered = tokio::time::timeout(limit, send(FLOOD))
            .await
            .expect("the flood ends in time");
        let grew = resident_mib() - before;
        let issued = relay.nonces.turn_issued();
        println!("{answered} answered, grew {grew:.1} MiB, turn issued {issued} nonces");
        assert!(answered >= FLOOD * 9 / 10, "{answered} of {FLOOD} answered");
        assert!(grew < FLOOD_GROWTH_MIB, "grew {grew:.1} MiB");
        assert_eq!(issued, 0);
    }

    /// This process's resident memory, in MiB.
    #[cfg(target_os = "linux")]
    fn resident_mib() -> f64 {
        voice_media::peer::resident_bytes() as f64 / (1024.0 * 1024.0)
    }
}
