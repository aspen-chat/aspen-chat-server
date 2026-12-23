//! What deployments say of each other and of the ones they know: a deployment's name
//! ([`Domain`]), how it came to be known ([`Origin`]), the protocol and software it runs, the
//! lists it may be on, and whether the gates admit it. `app::federation` and
//! `aspen_federation_core::policy` re-export each from where they use it, and add what needs
//! their state: the gates' policy, the plugins, this build's version.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use utoipa::ToSchema;

/// A deployment's name: a DNS name of at least two labels, in lowercase, with `:port` when it
/// is served on a port other than 443. It is never an IP address, since a deployment's
/// certificate and identity belong to a name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(try_from = "String", into = "String")]
#[schema(value_type = String, example = "chat.example.org")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub struct Domain(String);

#[derive(Debug, thiserror::Error)]
#[error("not a deployment domain")]
pub struct InvalidDomain;

impl Domain {
    /// Reads a domain as someone might write it: surrounding space and case do not matter, and
    /// `:443` is the same as no port.
    pub fn parse(text: &str) -> Result<Self, InvalidDomain> {
        let text = text.trim().to_ascii_lowercase();
        let (host, port) = match text.rsplit_once(':') {
            Some((host, port)) => {
                // Only digits: `u16::from_str` would take a leading `+`.
                if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(InvalidDomain);
                }
                let port: u16 = port.parse().map_err(|_| InvalidDomain)?;
                if port == 0 {
                    return Err(InvalidDomain);
                }
                (host, (port != 443).then_some(port))
            }
            None => (text.as_str(), None),
        };
        let host = host.strip_suffix('.').unwrap_or(host);
        let labels: Vec<&str> = host.split('.').collect();
        let label_ok = |label: &&str| {
            (1..=63).contains(&label.len())
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !label.starts_with('-')
                && !label.ends_with('-')
        };
        if host.len() > 253
            || labels.len() < 2
            || !labels.iter().all(label_ok)
            // A last label of digits alone would make an IPv4 address a domain.
            || labels.last().is_some_and(|l| l.bytes().all(|b| b.is_ascii_digit()))
            // Nor may a URL read it as one (`127.0x1` is 127.0.0.1 there), since a client
            // connects to an address without resolving it, past `app::outbound::PublicResolver`.
            || !matches!(url::Host::parse(host), Ok(url::Host::Domain(_)))
        {
            return Err(InvalidDomain);
        }
        Ok(Domain(match port {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        }))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Its host: the name without the port.
    pub fn host(&self) -> &str {
        self.0
            .split_once(':')
            .map_or(self.0.as_str(), |(host, _)| host)
    }

    /// Its host and every parent name of two labels or more, from the host up: those a block
    /// list entry may name to block it ([`Domain::blocked_by`]).
    pub fn covering_hosts(&self) -> Vec<&str> {
        let host = self.host();
        let mut hosts = vec![host];
        let mut rest = host;
        while let Some((_, parent)) = rest.split_once('.')
            && parent.contains('.')
        {
            hosts.push(parent);
            rest = parent;
        }
        hosts
    }

    /// Whether a block list entry naming `entry` blocks this deployment: it names this host or
    /// a parent of it, on any port, so a block cannot be walked around by a subdomain or
    /// another port. An allow list entry admits only the deployment it names.
    pub fn blocked_by(&self, entry: &Domain) -> bool {
        let (host, blocked) = (self.host(), entry.host());
        host == blocked
            || host
                .strip_suffix(blocked)
                .is_some_and(|sub| sub.ends_with('.'))
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for Domain {
    type Err = InvalidDomain;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

impl TryFrom<String> for Domain {
    type Error = InvalidDomain;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text)
    }
}

impl From<Domain> for String {
    fn from(domain: Domain) -> Self {
        domain.0
    }
}

#[cfg(feature = "database")]
crate::text_sql_traits!(Domain);

impl JsonSchema for Domain {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Domain".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "description": "A deployment's name: a DNS name of two or more labels, in lowercase, \
                with `:port` when it is not served on 443.",
            "examples": ["chat.example.org"]
        })
    }
}

/// How a deployment came to be known.
#[crate::open]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum Origin {
    /// Added from the Administration Dashboard.
    Administrator,
    /// Added from the terminal.
    Terminal,
    /// Recorded when it was first contacted.
    FirstContact,
}

crate::wire_name_traits!(Origin);
#[cfg(feature = "database")]
crate::text_sql_traits!(Origin);

/// The protocol version this deployment speaks, the newest it knows.
pub const PROTOCOL_VERSION: u32 = 1;
/// The oldest protocol version this deployment still speaks: every version released within the
/// support window, thirty-six months.
pub const MINIMUM_PROTOCOL_VERSION: u32 = 1;
/// The capabilities this deployment has beyond the baseline of `PROTOCOL_VERSION`.
pub const CAPABILITIES: &[&str] = &[ASSERTION_ONLY_WHILE_USED];

/// A home asked for an assertion `onlyWhileUsed` (`POST /auth/assertions`) signs one only while
/// it lists the deployment as one its user uses, and refuses (`deploymentLeft`) once they left
/// it, so a device signing in there to follow their others cannot list it again.
pub const ASSERTION_ONLY_WHILE_USED: &str = "assertionOnlyWhileUsed";

/// A deployment's protocol: the range of versions it speaks and its capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Protocol {
    /// The newest version it speaks.
    pub version: u32,
    /// The oldest version it still speaks.
    pub minimum: u32,
    /// What it can do beyond the baseline of its version: Aspen's capabilities by bare name, a
    /// fork's by a reversed domain of its own. Capabilities it does not know, a reader ignores.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

impl Protocol {
    pub fn ours() -> Self {
        Protocol {
            version: PROTOCOL_VERSION,
            minimum: MINIMUM_PROTOCOL_VERSION,
            capabilities: CAPABILITIES.iter().map(|c| (*c).to_string()).collect(),
        }
    }

    /// Its versions as people read them: `1`, or `2–4`.
    pub fn range(&self) -> String {
        if self.minimum == self.version {
            self.version.to_string()
        } else {
            format!("{}–{}", self.minimum, self.version)
        }
    }

    /// The version two deployments speak to each other in, the newest both know; `None` when
    /// their ranges do not meet.
    pub fn common_version(&self, other: &Protocol) -> Option<u32> {
        let version = self.version.min(other.version);
        (version >= self.minimum && version >= other.minimum).then_some(version)
    }
}

impl Default for Protocol {
    /// What a deployment that does not say speaks: the first version, with no capabilities.
    fn default() -> Self {
        Protocol {
            version: 1,
            minimum: 1,
            capabilities: Vec::new(),
        }
    }
}

/// The software a deployment runs, for people to read: Aspen's name and version, or a fork's.
/// Nothing decides anything by it; that is what `Protocol` is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Software {
    /// The software's name.
    pub name: String,
    /// Its version, as it writes it.
    pub version: String,
}

/// Whose crossing a gate governs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subject {
    Users,
    Bots,
}

/// Which way a list governs: one direction, or both through the one list they share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListDirection {
    Emigration,
    Immigration,
    Shared,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListKind {
    Allow,
    Block,
}

/// A list a deployment may be on, named by whose crossings it governs, which way, and whether
/// it allows or blocks. Only the lists the gates put in force are read; the others keep
/// their entries, so switching a gate from an allow list to a block list never turns the
/// deployments allowed into ones blocked.
#[crate::open(keep_names)]
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    ToSchema,
    JsonSchema,
    strum::VariantArray,
)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    feature = "database",
    derive(diesel::FromSqlRow, diesel::AsExpression),
    diesel(sql_type = diesel::sql_types::Text)
)]
pub enum FederationList {
    UsersEmigrationAllow,
    UsersEmigrationBlock,
    UsersImmigrationAllow,
    UsersImmigrationBlock,
    UsersSharedAllow,
    UsersSharedBlock,
    BotsEmigrationAllow,
    BotsEmigrationBlock,
    BotsImmigrationAllow,
    BotsImmigrationBlock,
    BotsSharedAllow,
    BotsSharedBlock,
}

crate::wire_name_traits!(FederationList);
#[cfg(feature = "database")]
crate::text_sql_traits!(FederationList);

impl FederationList {
    pub const ALL: &'static [Self] = <Self as strum::VariantArray>::VARIANTS;

    /// Not in a client build (`unknown_values`), where a list it does not know has no parts.
    #[cfg(not(feature = "unknown_values"))]
    pub fn parts(self) -> (Subject, ListDirection, ListKind) {
        use ListDirection as D;
        use ListKind as K;
        use Subject as S;
        match self {
            Self::UsersEmigrationAllow => (S::Users, D::Emigration, K::Allow),
            Self::UsersEmigrationBlock => (S::Users, D::Emigration, K::Block),
            Self::UsersImmigrationAllow => (S::Users, D::Immigration, K::Allow),
            Self::UsersImmigrationBlock => (S::Users, D::Immigration, K::Block),
            Self::UsersSharedAllow => (S::Users, D::Shared, K::Allow),
            Self::UsersSharedBlock => (S::Users, D::Shared, K::Block),
            Self::BotsEmigrationAllow => (S::Bots, D::Emigration, K::Allow),
            Self::BotsEmigrationBlock => (S::Bots, D::Emigration, K::Block),
            Self::BotsImmigrationAllow => (S::Bots, D::Immigration, K::Allow),
            Self::BotsImmigrationBlock => (S::Bots, D::Immigration, K::Block),
            Self::BotsSharedAllow => (S::Bots, D::Shared, K::Allow),
            Self::BotsSharedBlock => (S::Bots, D::Shared, K::Block),
        }
    }

    #[cfg(not(feature = "unknown_values"))]
    pub fn of(subject: Subject, direction: ListDirection, kind: ListKind) -> Self {
        *Self::ALL
            .iter()
            .find(|list| list.parts() == (subject, direction, kind))
            .expect("every combination of parts names a list")
    }
}

/// Who may cross between this deployment and another, as the gates and its lists decide now.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Admission {
    /// This deployment's users may use it.
    pub users_emigration: bool,
    /// Its users may use this deployment.
    pub users_immigration: bool,
    /// This deployment's bots may act there.
    pub bots_emigration: bool,
    /// Its bots may act on this deployment.
    pub bots_immigration: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_entries_cover_subdomains_and_ports() {
        let d = |text: &str| Domain::parse(text).unwrap();
        let evil = d("evil.org");
        for blocked in ["evil.org", "evil.org:8443", "a.evil.org", "b.a.evil.org:9"] {
            assert!(d(blocked).blocked_by(&evil), "{blocked}");
        }
        assert!(d("evil.org").blocked_by(&d("evil.org:8443")));
        for free in ["notevil.org", "evil.org.example", "org.evil", "vil.org"] {
            assert!(!d(free).blocked_by(&evil), "{free}");
        }
        assert_eq!(
            d("b.a.evil.org:9").covering_hosts(),
            vec!["b.a.evil.org", "a.evil.org", "evil.org"]
        );
        assert_eq!(d("evil.org").covering_hosts(), vec!["evil.org"]);
    }

    #[test]
    fn domains_are_read_as_people_write_them() {
        let d = |text: &str| Domain::parse(text).map(String::from).ok();
        assert_eq!(d(" Chat.Example.org "), Some("chat.example.org".into()));
        assert_eq!(d("chat.example.org:443"), Some("chat.example.org".into()));
        assert_eq!(
            d("alpha.localhost:8443"),
            Some("alpha.localhost:8443".into())
        );
        assert_eq!(d("chat.example.org."), Some("chat.example.org".into()));
        for bad in [
            "localhost",
            "10.0.0.1",
            "https://chat.example.org",
            "chat.example.org/path",
            "chat..example.org",
            "-chat.example.org",
            "chat.example.org:0",
            "chat.example.org:+80",
            "chat.example.org:99999",
            "chat_example.org",
            "[::1]:443",
            "127.0x1",
            "1.0x1:8443",
            "0x7f.0x0.0x0.0x1",
            "10.0x0a000001",
            "",
        ] {
            assert_eq!(d(bad), None, "{bad}");
        }
    }

    fn protocol(minimum: u32, version: u32) -> Protocol {
        Protocol {
            version,
            minimum,
            capabilities: vec!["org.example.extra".into()],
        }
    }

    #[test]
    fn deployments_speak_the_newest_version_both_know() {
        assert_eq!(protocol(1, 3).common_version(&protocol(2, 5)), Some(3));
        assert_eq!(protocol(1, 1).common_version(&protocol(1, 1)), Some(1));
        assert_eq!(protocol(1, 2).common_version(&protocol(3, 4)), None);
    }

    #[test]
    fn a_protocol_from_a_newer_deployment_reads() {
        let read: Protocol = serde_json::from_str(
            r#"{"version": 4, "minimum": 2, "capabilities": ["dms.v9"], "unheardOf": true}"#,
        )
        .unwrap();
        assert_eq!(read.common_version(&Protocol::ours()), None);
        let bare: Protocol = serde_json::from_str(r#"{"version": 1, "minimum": 1}"#).unwrap();
        assert_eq!(bare, Protocol::default());
    }
}
