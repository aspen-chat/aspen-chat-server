//! Which version of the Aspen protocol a deployment speaks, which capabilities beyond that
//! version's baseline it has, and what software it runs. `spec/federation.md` says how the
//! protocol evolves: within a version only by addition, with readers ignoring what they do not
//! know, and a feature added later named as a capability that others check before using it. A
//! capability a fork adds is named by a domain it controls, reversed (`org.example.feature`), so
//! no name of Aspen's own can ever collide with it.

use schemars::JsonSchema;

pub use aspen_wire::federation::{
    CAPABILITIES, MINIMUM_PROTOCOL_VERSION, PROTOCOL_VERSION, Protocol, Software,
};

/// This deployment's protocol, with each plugin it runs named as a capability by the plugin's id
/// (`app::plugin`), so other deployments and their clients know which annotation kinds and events
/// to expect.
pub fn with_plugins(plugins: &crate::plugin::Plugins) -> Protocol {
    let mut protocol = Protocol::ours();
    protocol
        .capabilities
        .extend(plugins.loaded().iter().map(|p| p.id.clone()));
    protocol
}

/// The software this deployment runs: Aspen, at this build's version.
pub fn our_software() -> Software {
    Software {
        name: "aspen".into(),
        version: crate::VERSION.into(),
    }
}

/// Every payload one deployment sends another, as `federation_schema.json` describes them: the
/// document each publishes, and the claims of the statements it signs (compact JWS, `ML-DSA-65-Ed25519`,
/// each kind with its own `typ`). Never instantiated, as `EventStreamProtocol` is not.
#[derive(JsonSchema)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct FederationProtocol {
    /// Served at `https://{domain}/.well-known/aspen`.
    pub document: super::keys::DeploymentDocument,
    /// The claims of an `aspen-assertion+jwt`.
    pub assertion: super::abroad::Assertion,
    /// The claims of an `aspen-key-handover+jwt`.
    pub handover: super::keys::Handover,
    /// The claims of an `aspen-notice+jwt`, POSTed to `/api/v1/federation/notices` at the
    /// home of the user it is about.
    pub notice: super::notices::Notice,
    /// The claims of an `aspen-standing-request+jwt`, POSTed as `{"request": …}` to
    /// `/api/v1/federation/standing` at a home.
    pub standing_request: super::standing::StandingRequest,
    /// The claims of the `aspen-standing+jwt` a home answers with, as `{"standing": …}`.
    pub standing: super::standing::StandingAnswer,
}
