//! What stands between the STUN and TURN port and `turn`'s server, so that what the server
//! keeps for the nonces it hands out grows with nothing a client sends.
//!
//! `turn` remembers every nonce it sends, and forgets one only when a request presents it after
//! it has expired. It sends one to every request that asks for a relay without credentials, and
//! to every request whose nonce it does not hold, before checking that request's
//! MESSAGE-INTEGRITY. So the gate answers those requests itself, with nonces it keeps nothing
//! for: each is a time and a MAC, keyed by a secret of this process, over that time and the
//! client's address. It hands `turn` only a request whose MESSAGE-INTEGRITY it has checked with
//! the key of a live transfer's credentials, and whose nonce is one of its own and current, and
//! it rewrites that request onto the one nonce `turn` holds, signing it again with the same key.
//! Clients never see `turn`'s nonces: any `turn` sends is replaced on the way out by one of the
//! gate's. What is neither a STUN message nor channel data never reaches `turn`.
//!
//! The gate asks `turn` for its nonce itself, with a request from `ASKING_FROM`, an address no
//! datagram comes from: first before the first request it hands on, and again once the nonce is
//! sure to have expired by `turn`'s clock, presenting it, which makes `turn` forget it as it hands
//! out the next. So `turn` holds one nonce. Two sockets asking at once can leave it one more that
//! it never forgets, at most once an hour for each socket but the first. A replayed request comes
//! from the address its nonce names and carries a valid MESSAGE-INTEGRITY, so it is handed on as
//! the original was, and adds no nonce.

use super::{Credentials, LivePorts, REALM};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use rand::RngExt as _;
use sha2::Sha256;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use stun::agent::TransactionId;
use stun::attributes::{
    ATTR_FINGERPRINT, ATTR_MESSAGE_INTEGRITY, ATTR_NONCE, ATTR_REALM, ATTR_USERNAME,
    ATTR_XOR_PEER_ADDRESS,
};
use stun::error_code::{
    CODE_BAD_REQUEST, CODE_FORBIDDEN, CODE_STALE_NONCE, CODE_UNAUTHORIZED, ErrorCode,
    ErrorCodeAttribute,
};
use stun::fingerprint::FINGERPRINT;
use stun::integrity::MessageIntegrity;
use stun::message::{
    CLASS_ERROR_RESPONSE, CLASS_REQUEST, METHOD_ALLOCATE, METHOD_CHANNEL_BIND,
    METHOD_CREATE_PERMISSION, METHOD_REFRESH, Message, MessageType, Setter,
};
use stun::textattrs::TextAttribute;
use tokio::net::UdpSocket;
use turn::proto::chandata::ChannelData;
use webrtc_util::Conn;

/// How long a nonce is accepted, the gate's and `turn`'s alike, as RFC 5766 suggests.
const NONCE_LIFETIME: Duration = Duration::from_secs(3600);
/// How long past `NONCE_LIFETIME` the gate waits before presenting `turn`'s nonce to be
/// replaced. The gate learns a nonce after `turn` made it, so by `turn`'s clock it is older; the
/// margin covers the gate's seconds being whole ones.
const EXPIRY_MARGIN: Duration = Duration::from_secs(2);
/// How long the gate waits for `turn` to answer its request for a nonce before asking again.
const ASKING_PATIENCE: Duration = Duration::from_secs(5);
/// The bytes of the MAC a nonce carries.
const NONCE_MAC_BYTES: usize = 16;
/// Where the gate's own requests to `turn` come from, as `turn` sees it. No datagram arrives from
/// port 0, and what `turn` sends there is read by the gate and sent nowhere.
const ASKING_FROM: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

/// The nonces of every socket the relay listens on: the key the gate's are made with, and the one
/// `turn` holds.
pub(super) struct Nonces {
    key: [u8; 32],
    /// What a nonce's time counts from.
    epoch: Instant,
    turns: Mutex<Turns>,
    /// How many nonces `turn` has handed out.
    turn_issued: AtomicU64,
}

/// What the gate knows of `turn`'s nonce. Times are seconds since the nonces' epoch.
enum Turns {
    Unknown,
    /// The gate has asked `turn` for one, at `since`.
    Asking {
        since: u64,
    },
    Known {
        nonce: String,
        learned: u64,
    },
}

/// What a request the gate hands on is to carry.
enum Carry {
    Nonce(String),
    /// Nothing yet: the gate asks `turn` first, with this request.
    Ask(Vec<u8>),
    /// Nothing: another socket is asking, and the client asks again.
    Wait,
}

impl Nonces {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            key: rand::rng().random(),
            epoch: Instant::now(),
            turns: Mutex::new(Turns::Unknown),
            turn_issued: AtomicU64::new(0),
        })
    }

    fn now(&self) -> u64 {
        self.epoch.elapsed().as_secs()
    }

    fn mac(&self, at: u64, from: SocketAddr) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length");
        mac.update(&at.to_be_bytes());
        match from.ip() {
            std::net::IpAddr::V4(ip) => mac.update(&ip.octets()),
            std::net::IpAddr::V6(ip) => mac.update(&ip.octets()),
        }
        mac.update(&from.port().to_be_bytes());
        mac
    }

    /// A nonce for `from`, made at `at`.
    fn issue_at(&self, at: u64, from: SocketAddr) -> String {
        let mac = self.mac(at, from).finalize().into_bytes();
        format!("{at:x}-{}", URL_SAFE_NO_PAD.encode(&mac[..NONCE_MAC_BYTES]))
    }

    /// Whether `nonce` is one the gate made for `from` no more than `NONCE_LIFETIME` before `now`.
    fn current_at(&self, nonce: &str, from: SocketAddr, now: u64) -> bool {
        let Some((at, mac)) = nonce.split_once('-') else {
            return false;
        };
        let (Ok(at), Ok(mac)) = (u64::from_str_radix(at, 16), URL_SAFE_NO_PAD.decode(mac)) else {
            return false;
        };
        at <= now
            && now - at < NONCE_LIFETIME.as_secs()
            && mac.len() == NONCE_MAC_BYTES
            && self.mac(at, from).verify_truncated_left(&mac).is_ok()
    }

    /// `turn`'s nonce, while it is current at `now`.
    fn known_at(&self, now: u64) -> Option<String> {
        match &*self.turns.lock().expect("turn's nonce") {
            Turns::Known { nonce, learned } if current(*learned, now) => Some(nonce.clone()),
            Turns::Known { .. } | Turns::Asking { .. } | Turns::Unknown => None,
        }
    }

    /// What a request handed on at `now` carries, asking `turn` when it has no current nonce.
    fn carry_at(&self, now: u64) -> Carry {
        let mut turns = self.turns.lock().expect("turn's nonce");
        let (ask, presenting) = match &*turns {
            Turns::Known { nonce, learned } => {
                if current(*learned, now) {
                    return Carry::Nonce(nonce.clone());
                }
                (true, Some(nonce.clone()))
            }
            Turns::Asking { since } => (
                now.saturating_sub(*since) >= ASKING_PATIENCE.as_secs(),
                None,
            ),
            Turns::Unknown => (true, None),
        };
        if !ask {
            return Carry::Wait;
        }
        *turns = Turns::Asking { since: now };
        Carry::Ask(asking(presenting.as_deref()))
    }

    fn learn_at(&self, nonce: String, now: u64) {
        self.turn_issued.fetch_add(1, Ordering::Relaxed);
        *self.turns.lock().expect("turn's nonce") = Turns::Known {
            nonce,
            learned: now,
        };
    }

    #[cfg(test)]
    pub(super) fn turn_issued(&self) -> u64 {
        self.turn_issued.load(Ordering::Relaxed)
    }
}

/// Whether `turn`'s nonce, learned at `learned`, is still one it holds at `now`.
fn current(learned: u64, now: u64) -> bool {
    now.saturating_sub(learned) < (NONCE_LIFETIME + EXPIRY_MARGIN).as_secs()
}

/// The gate's request for `turn`'s nonce: an Allocate without credentials, or, presenting an
/// expired nonce, with a MESSAGE-INTEGRITY `turn` reaches only after forgetting that nonce.
fn asking(presenting: Option<&str>) -> Vec<u8> {
    let mut setters: Vec<Box<dyn Setter>> = vec![
        Box::new(TransactionId::new()),
        Box::new(MessageType::new(METHOD_ALLOCATE, CLASS_REQUEST)),
    ];
    if let Some(nonce) = presenting {
        setters.push(Box::new(TextAttribute::new(ATTR_NONCE, nonce.to_string())));
        setters.push(Box::new(MessageIntegrity(Vec::new())));
    }
    let mut message = Message::new();
    message.build(&setters).expect("a request fits");
    message.raw
}

/// One socket the relay listens on, as `turn`'s server sees it.
pub(super) struct Gate {
    socket: UdpSocket,
    credentials: Arc<Credentials>,
    nonces: Arc<Nonces>,
    peers: Peers,
    /// The request held while the gate asks `turn` for its nonce, handed on once it has one.
    held: Mutex<Option<Held>>,
}

/// A request checked and waiting for `turn`'s nonce.
struct Held {
    request: Message,
    key: Vec<u8>,
    from: SocketAddr,
}

/// The peers a client may ask `turn` for a permission or a channel to: those the relay forwards
/// to, the other live allocations, all announced at one address. A permission for any other
/// address, or a channel to a port no live allocation holds, would be kept by `turn` (with a
/// task of its own) and used for nothing, so the gate refuses it with 403, which ends only that
/// peer at the client: libwebrtc drops the one candidate pair, and Firefox notes it and keeps
/// the allocation. So `turn` holds one permission for each allocation, and no more channels
/// than there are live allocations.
pub(super) struct Peers {
    pub(super) announced: IpAddr,
    pub(super) live: Arc<LivePorts>,
}

/// What the gate makes of the peers a request names.
#[derive(Debug, PartialEq, Eq)]
enum Judged {
    Allowed,
    Forbidden,
    Malformed,
}

impl Peers {
    /// Judges every XOR-PEER-ADDRESS of a CreatePermission or ChannelBind request; other
    /// requests name no peer.
    fn judge(&self, request: &Message) -> Judged {
        let channel = request.typ.method == METHOD_CHANNEL_BIND;
        if !channel && request.typ.method != METHOD_CREATE_PERMISSION {
            return Judged::Allowed;
        }
        let mut judged = Judged::Allowed;
        for attribute in &request.attributes.0 {
            if attribute.typ != ATTR_XOR_PEER_ADDRESS {
                continue;
            }
            let Some(peer) = xor_address(&attribute.value, &request.transaction_id) else {
                return Judged::Malformed;
            };
            let relayed = peer.ip().to_canonical() == self.announced.to_canonical()
                && (!channel || self.live.holds(peer.port()));
            if !relayed {
                judged = Judged::Forbidden;
            }
        }
        judged
    }
}

/// An XOR-PEER-ADDRESS's value decoded (RFC 8489, section 14.2).
fn xor_address(value: &[u8], transaction: &TransactionId) -> Option<SocketAddr> {
    const COOKIE: [u8; 4] = stun::message::MAGIC_COOKIE.to_be_bytes();
    let (&[_, family, port_high, port_low], address) = value.split_first_chunk::<4>()?;
    let port = u16::from_be_bytes([port_high ^ COOKIE[0], port_low ^ COOKIE[1]]);
    let mut mask = COOKIE.to_vec();
    mask.extend_from_slice(&transaction.0);
    let ip: IpAddr = match (family, address.len()) {
        (0x01, 4) => {
            let octets: [u8; 4] = std::array::from_fn(|i| address[i] ^ mask[i]);
            octets.into()
        }
        (0x02, 16) => {
            let octets: [u8; 16] = std::array::from_fn(|i| address[i] ^ mask[i]);
            octets.into()
        }
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

/// What the gate does with a datagram that arrived.
enum Admit {
    /// Hands it to `turn` as it is.
    Pass,
    /// Hands `turn` this in its place.
    Rewritten(Vec<u8>),
    /// Answers it with this, and `turn` never sees it.
    Answer(Vec<u8>),
    /// Holds it, and hands `turn` this request for its nonce from `ASKING_FROM`.
    Ask(Vec<u8>, Held),
    /// Drops it, and the client asks again.
    Drop,
}

impl Gate {
    pub(super) fn new(
        socket: UdpSocket,
        credentials: Arc<Credentials>,
        nonces: Arc<Nonces>,
        peers: Peers,
    ) -> Self {
        Self {
            socket,
            credentials,
            nonces,
            peers,
            held: Mutex::new(None),
        }
    }

    /// What to do with `datagram` from `from` at `now`. What is neither a STUN message nor
    /// channel data is dropped here: `turn` would only refuse it.
    fn admit(&self, datagram: &[u8], from: SocketAddr, now: u64) -> Admit {
        let Some(message) = stun_message(datagram) else {
            return if ChannelData::is_channel_data(datagram) {
                Admit::Pass
            } else {
                Admit::Drop
            };
        };
        if !authenticated(&message) {
            return Admit::Pass;
        }
        let request = message;
        if !request.contains(ATTR_MESSAGE_INTEGRITY) {
            return Admit::Answer(self.challenge(&request, CODE_UNAUTHORIZED, from, now));
        }
        let (Some(username), Some(realm), Some(nonce)) = (
            text(&request, ATTR_USERNAME),
            text(&request, ATTR_REALM),
            text(&request, ATTR_NONCE),
        ) else {
            return Admit::Answer(error(&request, CODE_BAD_REQUEST, Vec::new()));
        };
        let Some(key) = self.credentials.key(&username, &realm) else {
            return Admit::Answer(error(&request, CODE_BAD_REQUEST, Vec::new()));
        };
        if MessageIntegrity(key.clone())
            .check(&mut request.clone())
            .is_err()
        {
            return Admit::Answer(error(&request, CODE_BAD_REQUEST, Vec::new()));
        }
        if !self.nonces.current_at(&nonce, from, now) {
            return Admit::Answer(self.challenge(&request, CODE_STALE_NONCE, from, now));
        }
        match self.peers.judge(&request) {
            Judged::Allowed => {}
            Judged::Malformed => {
                return Admit::Answer(error(&request, CODE_BAD_REQUEST, Vec::new()));
            }
            Judged::Forbidden => return Admit::Answer(forbidden(&request, key)),
        }
        match self.nonces.carry_at(now) {
            Carry::Nonce(turns) => match signed_again(&request, &turns, key) {
                Some(rewritten) => Admit::Rewritten(rewritten),
                None => Admit::Answer(error(&request, CODE_BAD_REQUEST, Vec::new())),
            },
            Carry::Ask(asking) => Admit::Ask(asking, Held { request, key, from }),
            Carry::Wait => Admit::Drop,
        }
    }

    /// The held request, rewritten onto `turn`'s nonce, when there is one and the gate has it.
    fn release(&self, now: u64) -> Option<(Vec<u8>, SocketAddr)> {
        let held = self.held.lock().expect("held request").take()?;
        let turns = self.nonces.known_at(now)?;
        let rewritten = signed_again(&held.request, &turns, held.key)?;
        Some((rewritten, held.from))
    }

    /// An error answer to `request` carrying a nonce of the gate's for `from`.
    fn challenge(&self, request: &Message, code: ErrorCode, from: SocketAddr, now: u64) -> Vec<u8> {
        error(
            request,
            code,
            vec![
                Box::new(TextAttribute::new(
                    ATTR_NONCE,
                    self.nonces.issue_at(now, from),
                )),
                Box::new(TextAttribute::new(ATTR_REALM, REALM.to_string())),
            ],
        )
    }

    /// What `turn` sends `to` at `now`, with any nonce of its own learned and replaced by one of
    /// the gate's; `None` when it carries none.
    fn outgoing(&self, datagram: &[u8], to: SocketAddr, now: u64) -> Option<Vec<u8>> {
        if !stun::message::is_message(datagram) {
            return None;
        }
        let mut message = Message::new();
        message.raw = datagram.to_vec();
        message.decode().ok()?;
        let turns = text(&message, ATTR_NONCE)?;
        self.nonces.learn_at(turns, now);
        // `turn` sends nonces only in its 401 and 438 answers, which it does not sign.
        if message.contains(ATTR_MESSAGE_INTEGRITY) {
            return None;
        }
        let mut replaced = header_of(&message);
        for attribute in &message.attributes.0 {
            match attribute.typ {
                ATTR_NONCE => replaced.add(ATTR_NONCE, self.nonces.issue_at(now, to).as_bytes()),
                ATTR_FINGERPRINT => {}
                typ => replaced.add(typ, &attribute.value),
            }
        }
        if message.contains(ATTR_FINGERPRINT) {
            FINGERPRINT.add_to(&mut replaced).ok()?;
        }
        Some(replaced.raw)
    }
}

/// `datagram` decoded, when it is a STUN message.
fn stun_message(datagram: &[u8]) -> Option<Message> {
    if !stun::message::is_message(datagram) {
        return None;
    }
    let mut message = Message::new();
    message.raw = datagram.to_vec();
    message.decode().ok()?;
    Some(message)
}

/// Whether `message` is a request `turn` authenticates.
fn authenticated(message: &Message) -> bool {
    message.typ.class == CLASS_REQUEST
        && [
            METHOD_ALLOCATE,
            METHOD_REFRESH,
            METHOD_CREATE_PERMISSION,
            METHOD_CHANNEL_BIND,
        ]
        .contains(&message.typ.method)
}

fn text(message: &Message, attribute: stun::attributes::AttrType) -> Option<String> {
    TextAttribute::get_from_as(message, attribute)
        .ok()
        .map(|text| text.text)
}

/// A message of `message`'s type and transaction, with no attributes yet.
fn header_of(message: &Message) -> Message {
    header(message, message.typ)
}

fn header(message: &Message, typ: MessageType) -> Message {
    let mut header = Message::new();
    header.typ = typ;
    header.transaction_id = message.transaction_id;
    header.write_header();
    header
}

/// An error answer to `request` with `code` and `more` after it.
fn error(request: &Message, code: ErrorCode, more: Vec<Box<dyn Setter>>) -> Vec<u8> {
    let mut answer = header(
        request,
        MessageType::new(request.typ.method, CLASS_ERROR_RESPONSE),
    );
    let mut setters: Vec<Box<dyn Setter>> = vec![Box::new(ErrorCodeAttribute {
        code,
        reason: Vec::new(),
    })];
    setters.extend(more);
    for setter in setters {
        setter.add_to(&mut answer).expect("an error answer fits");
    }
    answer.raw
}

/// A 403 answer to `request`, signed with `key` as any answer to a signed request is.
fn forbidden(request: &Message, key: Vec<u8>) -> Vec<u8> {
    error(
        request,
        CODE_FORBIDDEN,
        vec![Box::new(MessageIntegrity(key)), Box::new(FINGERPRINT)],
    )
}

/// `request` with `nonce` in place of its own, signed again with `key`: what precedes its
/// MESSAGE-INTEGRITY, which is all that MESSAGE-INTEGRITY covers, and a FINGERPRINT if it had one.
fn signed_again(request: &Message, nonce: &str, key: Vec<u8>) -> Option<Vec<u8>> {
    let mut rewritten = header_of(request);
    for attribute in &request.attributes.0 {
        match attribute.typ {
            ATTR_MESSAGE_INTEGRITY => break,
            ATTR_NONCE => rewritten.add(ATTR_NONCE, nonce.as_bytes()),
            typ => rewritten.add(typ, &attribute.value),
        }
    }
    MessageIntegrity(key).add_to(&mut rewritten).ok()?;
    if request.contains(ATTR_FINGERPRINT) {
        FINGERPRINT.add_to(&mut rewritten).ok()?;
    }
    Some(rewritten.raw)
}

/// Copies `datagram` into `buf` for `turn`, when it fits. One that does not (a nonce of `turn`'s
/// longer than the client's) is dropped as one lost on the way, and the client asks again.
fn handed(buf: &mut [u8], datagram: &[u8]) -> Option<usize> {
    buf.get_mut(..datagram.len())?.copy_from_slice(datagram);
    Some(datagram.len())
}

#[async_trait]
impl Conn for Gate {
    async fn connect(&self, addr: SocketAddr) -> Result<(), webrtc_util::Error> {
        self.socket.connect(addr).await?;
        Ok(())
    }

    async fn recv(&self, buf: &mut [u8]) -> Result<usize, webrtc_util::Error> {
        Ok(self.socket.recv(buf).await?)
    }

    async fn recv_from(&self, buf: &mut [u8]) -> Result<(usize, SocketAddr), webrtc_util::Error> {
        // `turn` reads a socket's requests one at a time, answering each before reading the
        // next, so by now it has answered the gate's request for its nonce.
        if let Some((request, from)) = self.release(self.nonces.now())
            && let Some(n) = handed(buf, &request)
        {
            return Ok((n, from));
        }
        loop {
            let (n, from) = self.socket.recv_from(buf).await?;
            match self.admit(&buf[..n], from, self.nonces.now()) {
                Admit::Pass => return Ok((n, from)),
                Admit::Rewritten(rewritten) => {
                    if let Some(n) = handed(buf, &rewritten) {
                        return Ok((n, from));
                    }
                }
                Admit::Answer(answer) => {
                    // A lost answer is a lost datagram: the client asks again.
                    let _ = self.socket.send_to(&answer, from).await;
                }
                Admit::Ask(asking, held) => {
                    *self.held.lock().expect("held request") = Some(held);
                    if let Some(n) = handed(buf, &asking) {
                        return Ok((n, ASKING_FROM));
                    }
                }
                Admit::Drop => {}
            }
        }
    }

    async fn send(&self, buf: &[u8]) -> Result<usize, webrtc_util::Error> {
        Ok(self.socket.send(buf).await?)
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> Result<usize, webrtc_util::Error> {
        let replaced = self.outgoing(buf, target, self.nonces.now());
        if target == ASKING_FROM {
            return Ok(buf.len());
        }
        match replaced {
            Some(replaced) => {
                self.socket.send_to(&replaced, target).await?;
                Ok(buf.len())
            }
            None => Ok(self.socket.send_to(buf, target).await?),
        }
    }

    fn local_addr(&self) -> Result<SocketAddr, webrtc_util::Error> {
        Ok(self.socket.local_addr()?)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        self.socket.peer_addr().ok()
    }

    async fn close(&self) -> Result<(), webrtc_util::Error> {
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use stun::agent::TransactionId;
    use stun::message::{CLASS_SUCCESS_RESPONSE, Getter};
    use turn::auth::generate_auth_key;
    use turn::proto::PROTO_UDP;
    use turn::proto::reqtrans::RequestedTransport;

    fn from(port: u16) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, 1], port))
    }

    const USER: &str = "offer:receiver:s";
    /// Where the test gate's allocations are announced.
    const RELAYED_AT: IpAddr = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7));

    /// A gate for a relaying server with `USER`'s transfer live.
    async fn gate() -> Gate {
        let credentials = Credentials {
            relaying: true,
            secret: [7; 32],
            live: Arc::default(),
        };
        credentials
            .live
            .lock()
            .unwrap()
            .insert(USER.to_string(), HashSet::new());
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peers = Peers {
            announced: RELAYED_AT,
            live: Arc::default(),
        };
        Gate::new(socket, Arc::new(credentials), Nonces::new(), peers)
    }

    fn key(gate: &Gate) -> Vec<u8> {
        gate.credentials.key(USER, REALM).unwrap()
    }

    /// An Allocate, signed with `key` when there is one, with a FINGERPRINT.
    fn allocate(nonce: Option<&str>, key: Option<Vec<u8>>) -> Vec<u8> {
        let mut setters: Vec<Box<dyn Setter>> = vec![
            Box::new(TransactionId::new()),
            Box::new(MessageType::new(METHOD_ALLOCATE, CLASS_REQUEST)),
            Box::new(RequestedTransport {
                protocol: PROTO_UDP,
            }),
        ];
        if let Some(nonce) = nonce {
            setters.push(Box::new(TextAttribute::new(
                ATTR_USERNAME,
                USER.to_string(),
            )));
            setters.push(Box::new(TextAttribute::new(ATTR_REALM, REALM.to_string())));
            setters.push(Box::new(TextAttribute::new(ATTR_NONCE, nonce.to_string())));
        }
        if let Some(key) = key {
            setters.push(Box::new(MessageIntegrity(key)));
        }
        setters.push(Box::new(FINGERPRINT));
        let mut message = Message::new();
        message.build(&setters).unwrap();
        message.raw
    }

    fn decoded(raw: &[u8]) -> Message {
        let mut message = Message::new();
        message.raw = raw.to_vec();
        message.decode().unwrap();
        message
    }

    /// The code and nonce of an error answer.
    fn refusal(admitted: Admit) -> (u16, Option<String>) {
        let Admit::Answer(answer) = admitted else {
            panic!("the gate answers");
        };
        let answer = decoded(&answer);
        assert_eq!(answer.typ.class, CLASS_ERROR_RESPONSE);
        let mut code = ErrorCodeAttribute::default();
        code.get_from(&answer).unwrap();
        (code.code.0, text(&answer, ATTR_NONCE))
    }

    #[tokio::test]
    async fn a_request_without_credentials_is_answered_by_the_gate_with_a_nonce_of_its_own() {
        let gate = gate().await;
        let (code, nonce) = refusal(gate.admit(&allocate(None, None), from(5000), 10));
        assert_eq!(code, 401);
        assert!(gate.nonces.current_at(&nonce.unwrap(), from(5000), 10));
        assert!(gate.nonces.known_at(10).is_none());
    }

    #[tokio::test]
    async fn a_signed_request_reaches_turn_on_turns_nonce_signed_again() {
        let gate = gate().await;
        let ours = gate.nonces.issue_at(10, from(5000));
        let request = allocate(Some(&ours), Some(key(&gate)));
        gate.nonces.learn_at("turns".to_string(), 10);
        let Admit::Rewritten(rewritten) = gate.admit(&request, from(5000), 10) else {
            panic!("handed on rewritten");
        };
        let mut rewritten = decoded(&rewritten);
        assert_eq!(text(&rewritten, ATTR_NONCE).as_deref(), Some("turns"));
        assert_eq!(text(&rewritten, ATTR_USERNAME).as_deref(), Some(USER));
        let mut transport = RequestedTransport::default();
        transport.get_from(&rewritten).unwrap();
        assert_eq!(transport.protocol, PROTO_UDP);
        FINGERPRINT.check(&rewritten).unwrap();
        MessageIntegrity(key(&gate)).check(&mut rewritten).unwrap();
        assert!(
            MessageIntegrity(generate_auth_key(USER, REALM, "another password"))
                .check(&mut rewritten)
                .is_err()
        );
    }

    /// The nonce in what the gate hands `turn` to ask for its own, and whether it is signed.
    fn asked(admitted: Admit) -> (Option<String>, bool, Held) {
        let Admit::Ask(asking, held) = admitted else {
            panic!("the gate asks turn");
        };
        let asking = decoded(&asking);
        assert_eq!(asking.typ, MessageType::new(METHOD_ALLOCATE, CLASS_REQUEST));
        let signed = asking.contains(ATTR_MESSAGE_INTEGRITY);
        (text(&asking, ATTR_NONCE), signed, held)
    }

    #[tokio::test]
    async fn the_gate_asks_turn_for_its_nonce_first_and_again_once_it_has_expired() {
        let gate = gate().await;
        let request = |now| {
            allocate(
                Some(&gate.nonces.issue_at(now, from(5000))),
                Some(key(&gate)),
            )
        };
        // With none known, the first signed request is held while the gate asks, unsigned.
        let (nonce, signed, held) = asked(gate.admit(&request(10), from(5000), 10));
        assert_eq!((nonce, signed), (None, false));
        assert_eq!(held.from, from(5000));
        *gate.held.lock().unwrap() = Some(held);
        // A request meanwhile, on this socket or another, is dropped rather than asking twice.
        assert!(matches!(
            gate.admit(&request(10), from(5000), 11),
            Admit::Drop
        ));
        assert!(gate.release(11).is_none());
        // Had `turn` not answered, the gate asks again after `ASKING_PATIENCE`; once it has,
        // the held request goes on, rewritten.
        let (asking, held) = match gate.admit(&request(20), from(5000), 20) {
            Admit::Ask(asking, held) => (asking, held),
            _ => panic!("asks again after ASKING_PATIENCE"),
        };
        assert!(
            decoded(&asking)
                .attributes
                .0
                .iter()
                .all(|a| a.typ != ATTR_NONCE)
        );
        *gate.held.lock().unwrap() = Some(held);
        gate.nonces.learn_at("first".to_string(), 20);
        let (released, to) = gate.release(20).expect("released");
        assert_eq!(to, from(5000));
        assert_eq!(
            text(&decoded(&released), ATTR_NONCE).as_deref(),
            Some("first")
        );
        assert!(gate.release(20).is_none());
        // Until turn's nonce has expired by its clock too, requests carry it.
        let expired = 20 + (NONCE_LIFETIME + EXPIRY_MARGIN).as_secs();
        assert!(matches!(
            gate.admit(&request(expired - 1), from(5000), expired - 1),
            Admit::Rewritten(_)
        ));
        // Then the gate presents it, signed so that `turn` forgets it as it hands out the next.
        let (nonce, signed, _) = asked(gate.admit(&request(expired), from(5000), expired));
        assert_eq!((nonce.as_deref(), signed), (Some("first"), true));
    }

    #[tokio::test]
    async fn an_old_nonce_is_answered_438_with_a_fresh_one() {
        let gate = gate().await;
        let lifetime = NONCE_LIFETIME.as_secs();
        let old = gate.nonces.issue_at(0, from(5000));
        let request = allocate(Some(&old), Some(key(&gate)));
        let (code, nonce) = refusal(gate.admit(&request, from(5000), lifetime));
        assert_eq!(code, 438);
        assert!(
            gate.nonces
                .current_at(&nonce.unwrap(), from(5000), lifetime)
        );
        // One made for another address is as good as none.
        let elsewhere = gate.nonces.issue_at(10, from(5001));
        let request = allocate(Some(&elsewhere), Some(key(&gate)));
        assert_eq!(refusal(gate.admit(&request, from(5000), 10)).0, 438);
    }

    #[tokio::test]
    async fn a_request_signed_wrongly_or_for_no_live_transfer_is_refused_at_the_gate() {
        let gate = gate().await;
        gate.nonces.learn_at("turns".to_string(), 10);
        let ours = gate.nonces.issue_at(10, from(5000));
        let wrong = generate_auth_key(USER, REALM, "a guess");
        let request = allocate(Some(&ours), Some(wrong));
        assert_eq!(refusal(gate.admit(&request, from(5000), 10)), (400, None));
        // MESSAGE-INTEGRITY present but nothing to check it by.
        let mut unnamed = Message::new();
        unnamed
            .build(&[
                Box::new(TransactionId::new()),
                Box::new(MessageType::new(METHOD_REFRESH, CLASS_REQUEST)),
                Box::new(MessageIntegrity(key(&gate))),
            ])
            .unwrap();
        assert_eq!(
            refusal(gate.admit(&unnamed.raw, from(5000), 10)),
            (400, None)
        );
        // Rightly signed, once its transfer has ended.
        let request = allocate(Some(&ours), Some(key(&gate)));
        gate.credentials.live.lock().unwrap().clear();
        assert_eq!(refusal(gate.admit(&request, from(5000), 10)), (400, None));
    }

    #[tokio::test]
    async fn what_turn_does_not_authenticate_goes_to_it_as_it_came() {
        let gate = gate().await;
        let mut binding = Message::new();
        binding
            .build(&[
                Box::new(TransactionId::new()),
                Box::new(MessageType::new(
                    stun::message::METHOD_BINDING,
                    CLASS_REQUEST,
                )),
            ])
            .unwrap();
        assert!(matches!(
            gate.admit(&binding.raw, from(5000), 10),
            Admit::Pass
        ));
        // A response, and what is not STUN at all (channel data).
        let mut response = Message::new();
        response
            .build(&[
                Box::new(TransactionId::new()),
                Box::new(MessageType::new(METHOD_ALLOCATE, CLASS_SUCCESS_RESPONSE)),
            ])
            .unwrap();
        assert!(matches!(
            gate.admit(&response.raw, from(5000), 10),
            Admit::Pass
        ));
        assert!(matches!(
            gate.admit(&[0x40, 0, 0, 4, 1, 2, 3, 4], from(5000), 10),
            Admit::Pass
        ));
    }

    #[tokio::test]
    async fn what_is_neither_stun_nor_channel_data_is_dropped_at_the_gate() {
        let gate = gate().await;
        let mut binding = Message::new();
        binding
            .build(&[
                Box::new(TransactionId::new()),
                Box::new(MessageType::new(
                    stun::message::METHOD_BINDING,
                    CLASS_REQUEST,
                )),
            ])
            .unwrap();
        // A STUN header whose attributes run past its end.
        let mut cut = binding.raw.clone();
        cut[3] = 8;
        for datagram in [
            &b""[..],
            b"GET / HTTP/1.1",
            &[0x40, 0, 0, 9, 1, 2, 3, 4],
            &[0x10, 0, 0, 4, 1, 2, 3, 4],
            &cut,
        ] {
            assert!(
                matches!(gate.admit(datagram, from(5000), 10), Admit::Drop),
                "{datagram:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_nonce_turn_sends_is_learned_and_replaced_by_one_of_the_gates() {
        let gate = gate().await;
        let request = decoded(&allocate(None, None));
        let mut stale = header(
            &request,
            MessageType::new(METHOD_ALLOCATE, CLASS_ERROR_RESPONSE),
        );
        let setters: Vec<Box<dyn Setter>> = vec![
            Box::new(ErrorCodeAttribute {
                code: CODE_STALE_NONCE,
                reason: Vec::new(),
            }),
            Box::new(TextAttribute::new(ATTR_NONCE, "turns".to_string())),
            Box::new(TextAttribute::new(ATTR_REALM, REALM.to_string())),
        ];
        for setter in setters {
            setter.add_to(&mut stale).unwrap();
        }
        let sent = gate.outgoing(&stale.raw, from(5000), 10).expect("replaced");
        assert_eq!(gate.nonces.known_at(10).as_deref(), Some("turns"));
        assert_eq!(gate.nonces.turn_issued(), 1);
        let sent = decoded(&sent);
        assert_eq!(sent.transaction_id, request.transaction_id);
        assert_eq!(text(&sent, ATTR_REALM).as_deref(), Some(REALM));
        let nonce = text(&sent, ATTR_NONCE).unwrap();
        assert!(gate.nonces.current_at(&nonce, from(5000), 10));
        // What carries no nonce goes out as it is.
        assert!(gate.outgoing(&request.raw, from(5000), 10).is_none());
    }

    #[test]
    fn a_nonce_is_good_for_its_address_within_its_lifetime() {
        let nonces = Nonces::new();
        let lifetime = NONCE_LIFETIME.as_secs();
        let nonce = nonces.issue_at(100, from(5000));
        assert!(nonces.current_at(&nonce, from(5000), 100));
        assert!(nonces.current_at(&nonce, from(5000), 100 + lifetime - 1));
        assert!(!nonces.current_at(&nonce, from(5000), 100 + lifetime));
        // Not before it was made, nor from another address or port.
        assert!(!nonces.current_at(&nonce, from(5000), 99));
        assert!(!nonces.current_at(&nonce, from(5001), 100));
        assert!(!nonces.current_at(&nonce, SocketAddr::from(([192, 0, 2, 2], 5000)), 100));
        // Nor with its time or MAC altered, nor another process's.
        let (_, mac) = nonce.split_once('-').unwrap();
        assert!(!nonces.current_at(&format!("{:x}-{mac}", 101), from(5000), 101));
        let mut bytes = URL_SAFE_NO_PAD.decode(mac).unwrap();
        bytes[0] ^= 1;
        let altered = format!("{:x}-{}", 100, URL_SAFE_NO_PAD.encode(&bytes));
        assert!(!nonces.current_at(&altered, from(5000), 100));
        assert!(!Nonces::new().current_at(&nonce, from(5000), 100));
        for malformed in ["", "-", "64", "64-", "zz-AAAA", "64-!!"] {
            assert!(
                !nonces.current_at(malformed, from(5000), 100),
                "{malformed}"
            );
        }
    }

    /// A CreatePermission, or a ChannelBind when `channel` is, naming `peers`, signed by `USER`.
    fn naming(gate: &Gate, channel: bool, peers: &[SocketAddr]) -> Vec<u8> {
        let method = if channel {
            METHOD_CHANNEL_BIND
        } else {
            METHOD_CREATE_PERMISSION
        };
        let mut setters: Vec<Box<dyn Setter>> = vec![
            Box::new(TransactionId::new()),
            Box::new(MessageType::new(method, CLASS_REQUEST)),
        ];
        if channel {
            setters.push(Box::new(turn::proto::channum::ChannelNumber(0x4000)));
        }
        for peer in peers {
            setters.push(Box::new(turn::proto::peeraddr::PeerAddress {
                ip: peer.ip(),
                port: peer.port(),
            }));
        }
        setters.push(Box::new(TextAttribute::new(
            ATTR_USERNAME,
            USER.to_string(),
        )));
        setters.push(Box::new(TextAttribute::new(ATTR_REALM, REALM.to_string())));
        setters.push(Box::new(TextAttribute::new(
            ATTR_NONCE,
            gate.nonces.issue_at(10, from(5000)),
        )));
        setters.push(Box::new(MessageIntegrity(key(gate))));
        setters.push(Box::new(FINGERPRINT));
        let mut message = Message::new();
        message.build(&setters).unwrap();
        message.raw
    }

    #[tokio::test]
    async fn a_permission_or_channel_to_anything_but_another_allocation_is_refused_at_the_gate() {
        let gate = gate().await;
        gate.nonces.learn_at("turns".to_string(), 10);
        gate.peers.live.add(40_000);
        let relayed = |port| SocketAddr::new(RELAYED_AT, port);
        let elsewhere = SocketAddr::from(([203, 0, 113, 9], 40_000));
        let mapped = SocketAddr::new(
            IpAddr::V6(Ipv4Addr::new(198, 51, 100, 7).to_ipv6_mapped()),
            40_000,
        );
        let handed =
            |request: Vec<u8>| matches!(gate.admit(&request, from(5000), 10), Admit::Rewritten(_));
        let forbidden = |request: Vec<u8>| {
            let Admit::Answer(answer) = gate.admit(&request, from(5000), 10) else {
                panic!("the gate answers");
            };
            let mut answer = decoded(&answer);
            let mut code = ErrorCodeAttribute::default();
            code.get_from(&answer).unwrap();
            MessageIntegrity(key(&gate)).check(&mut answer).unwrap();
            code.code.0 == 403
        };

        // A permission is for an address, so any port of the relay's.
        assert!(handed(naming(&gate, false, &[relayed(40_000)])));
        assert!(handed(naming(&gate, false, &[relayed(41_000)])));
        assert!(handed(naming(&gate, false, &[mapped])));
        assert!(forbidden(naming(&gate, false, &[elsewhere])));
        assert!(forbidden(naming(
            &gate,
            false,
            &[relayed(40_000), elsewhere]
        )));
        assert!(forbidden(naming(
            &gate,
            false,
            &[SocketAddr::from((
                [0x2001, 0xdb8, 0, 0, 0, 0, 0, 7],
                40_000
            ))]
        )));
        // A channel is for a port, which a live allocation must hold.
        assert!(handed(naming(&gate, true, &[relayed(40_000)])));
        assert!(forbidden(naming(&gate, true, &[relayed(41_000)])));
        assert!(forbidden(naming(&gate, true, &[elsewhere])));
        // Other requests name no peer.
        let request = allocate(
            Some(&gate.nonces.issue_at(10, from(5000))),
            Some(key(&gate)),
        );
        assert!(handed(request));
    }

    #[test]
    fn a_peer_address_reads_back_as_turn_writes_it() {
        for peer in [
            SocketAddr::from(([198, 51, 100, 7], 40_000)),
            SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 7], 1)),
            SocketAddr::from(([0, 0, 0, 0, 0, 0xffff, 0xc633, 0x6407], 65_535)),
        ] {
            let mut message = Message::new();
            message
                .build(&[
                    Box::new(TransactionId::new()),
                    Box::new(MessageType::new(METHOD_CREATE_PERMISSION, CLASS_REQUEST)),
                    Box::new(turn::proto::peeraddr::PeerAddress {
                        ip: peer.ip(),
                        port: peer.port(),
                    }),
                ])
                .unwrap();
            let message = decoded(&message.raw);
            let value = &message.attributes.0[0].value;
            assert_eq!(
                xor_address(value, &message.transaction_id),
                Some(peer),
                "{peer}"
            );
            assert_eq!(
                xor_address(&value[..value.len() - 1], &message.transaction_id),
                None
            );
        }
    }
}
