//! A deployment's name ([`Domain`], which `aspen_wire` holds), as written in configuration, URLs,
//! and the directory.

use super::WELL_KNOWN_PATH;
use crate::aspen_config::FederationConfig;
pub use aspen_wire::federation::{Domain, InvalidDomain};

/// Where `domain` publishes its document.
pub fn document_url(domain: &Domain) -> String {
    format!("https://{domain}{WELL_KNOWN_PATH}")
}

/// This deployment's own domain, if it has one.
pub fn own_domain(config: &FederationConfig) -> Option<Domain> {
    config.domain.as_deref().and_then(|d| Domain::parse(d).ok())
}
